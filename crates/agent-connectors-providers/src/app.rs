use agent_connectors::{ErrorCode, SanitizedError};
use serde_json::{json, Value};

use crate::{error, identifier, Operation, Route, Source, PAGE_SIZE};

/// Each instance is bound to one repository, folder, label or skill collection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum App {
    #[cfg(feature = "github")]
    GitHub,
    #[cfg(feature = "outlook")]
    Outlook,
    #[cfg(feature = "gmail")]
    Gmail,
    #[cfg(feature = "custom-app")]
    Skill(String),
}

impl App {
    pub(crate) fn profile(&self) -> (String, String) {
        match self {
            #[cfg(feature = "github")]
            Self::GitHub => ("github.pulls".into(), "pull_requests:read".into()),
            #[cfg(feature = "outlook")]
            Self::Outlook => ("outlook.messages".into(), "Mail.ReadBasic".into()),
            #[cfg(feature = "gmail")]
            Self::Gmail => (
                "gmail.messages".into(),
                "https://www.googleapis.com/auth/gmail.metadata".into(),
            ),
            #[cfg(feature = "custom-app")]
            Self::Skill(id) => (format!("skill.{id}"), format!("skills:{id}:read")),
        }
    }

    pub(crate) fn valid_collection(&self, name: &str) -> bool {
        match self {
            #[cfg(feature = "github")]
            Self::GitHub => name
                .split_once('/')
                .is_some_and(|(owner, repo)| identifier(owner) && identifier(repo)),
            #[cfg(feature = "custom-app")]
            Self::Skill(id) => identifier(id) && identifier(name),
            #[cfg(any(feature = "outlook", feature = "gmail"))]
            _ => identifier(name),
        }
    }

    pub(crate) fn valid_id(&self, id: &str) -> bool {
        #[cfg(feature = "github")]
        if matches!(self, Self::GitHub) {
            return id
                .parse::<u64>()
                .is_ok_and(|n| n > 0 && n.to_string() == id);
        }
        identifier(id)
    }

    pub(crate) fn route(&self, collection: &str, operation: &Operation, version: &str) -> Route {
        match (self, collection, operation, version) {
            #[cfg(feature = "github")]
            (Self::GitHub, collection, operation, _) => {
                let base = format!("https://api.github.com/repos/{collection}/pulls");
                Route::Get(match operation {
                    Operation::List => format!("{base}?per_page={PAGE_SIZE}"),
                    Operation::Read(id) => format!("{base}/{id}"),
                })
            }
            #[cfg(feature = "outlook")]
            (Self::Outlook, collection, operation, _) => {
                let base = format!(
                    "https://graph.microsoft.com/v1.0/me/mailFolders/{collection}/messages"
                );
                Route::Get(match operation {
                    Operation::List => format!("{base}?$select=id&$top={PAGE_SIZE}"),
                    Operation::Read(id) => format!("{base}/{id}?$select=id,parentFolderId,subject"),
                })
            }
            #[cfg(feature = "gmail")]
            (Self::Gmail, collection, operation, _) => {
                let base = "https://gmail.googleapis.com/gmail/v1/users/me/messages";
                Route::Get(match operation {
                    Operation::List => {
                        format!("{base}?labelIds={collection}&maxResults={PAGE_SIZE}")
                    }
                    Operation::Read(id) => {
                        format!("{base}/{id}?format=METADATA&metadataHeaders=Subject")
                    }
                })
            }
            #[cfg(feature = "custom-app")]
            (Self::Skill(id), _, _, version) => Route::Skill {
                id: id.clone(),
                version: version.into(),
            },
        }
    }

    fn list(&self, data: &Value) -> Option<Vec<String>> {
        let rows = match self {
            #[cfg(feature = "github")]
            Self::GitHub => data.as_array()?,
            #[cfg(feature = "outlook")]
            Self::Outlook => data["value"].as_array()?,
            #[cfg(feature = "gmail")]
            Self::Gmail => {
                if data.get("messages").is_none() && data["resultSizeEstimate"] == 0 {
                    return Some(Vec::new());
                }
                data["messages"].as_array()?
            }
            #[cfg(feature = "custom-app")]
            Self::Skill(_) if data.as_object()?.len() == 1 => data["ids"].as_array()?,
            #[cfg(feature = "custom-app")]
            Self::Skill(_) => return None,
        };
        if rows.len() > PAGE_SIZE {
            return None;
        }
        let mut ids = Vec::new();
        for row in rows {
            let id = match self {
                #[cfg(feature = "github")]
                Self::GitHub => row["number"].as_u64()?.to_string(),
                #[cfg(feature = "outlook")]
                Self::Outlook => row["id"].as_str()?.to_owned(),
                #[cfg(feature = "gmail")]
                Self::Gmail => row["id"].as_str()?.to_owned(),
                #[cfg(feature = "custom-app")]
                Self::Skill(_) => row.as_str()?.to_owned(),
            };
            if !self.valid_id(&id) || ids.contains(&id) {
                return None;
            }
            ids.push(id);
        }
        Some(ids)
    }

    fn title<'a>(&self, data: &'a Value, collection: &str, id: &str) -> Option<&'a str> {
        match self {
            #[cfg(feature = "github")]
            Self::GitHub => {
                if data["number"].as_u64()?.to_string() != id
                    || data["base"]["repo"]["full_name"] != collection
                {
                    return None;
                }
                data["title"].as_str()
            }
            #[cfg(feature = "outlook")]
            Self::Outlook => {
                if data["id"] != id || data["parentFolderId"] != collection {
                    return None;
                }
                data["subject"].as_str()
            }
            #[cfg(feature = "gmail")]
            Self::Gmail => {
                if data["id"] != id || !data["labelIds"].as_array()?.iter().any(|v| v == collection)
                {
                    return None;
                }
                let mut subjects = data["payload"]["headers"].as_array()?.iter().filter(|h| {
                    h["name"]
                        .as_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case("Subject"))
                });
                let subject = subjects.next()?["value"].as_str()?;
                subjects.next().is_none().then_some(subject)
            }
            #[cfg(feature = "custom-app")]
            Self::Skill(_) => {
                if data.as_object()?.len() != 3
                    || data["id"] != id
                    || data["collection"] != collection
                {
                    return None;
                }
                data["title"].as_str()
            }
        }
    }

    pub(crate) fn decode(
        &self,
        body: &[u8],
        source: Source,
        collection: &str,
        selected: &[String],
        op: &Operation,
    ) -> Result<String, SanitizedError> {
        let failed = || error(ErrorCode::Failed);
        let data: Value = serde_json::from_slice(body).map_err(|_| failed())?;
        if data.get("error").is_some() || data.get("errors").is_some() {
            return Err(failed());
        }
        let source = match source {
            Source::Fixture => "fixture",
            Source::Service => "service",
        };
        let result = match op {
            Operation::List => {
                let mut ids = self.list(&data).ok_or_else(failed)?;
                ids.retain(|id| selected.contains(id));
                json!({"source":source, "ids":ids})
            }
            Operation::Read(id) => {
                let title = self.title(&data, collection, id).ok_or_else(failed)?;
                if title.len() > 512 || title.chars().any(char::is_control) {
                    return Err(failed());
                }
                json!({"source":source,"title":agent_connectors::redact_sensitive(title)})
            }
        };
        Ok(result.to_string())
    }
}
