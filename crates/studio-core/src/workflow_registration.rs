//! Canonical workflow registration material shared by the outbox and transport.

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhoneRegistrationEvidence {
    pub ticket: String,
    pub seal: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowRegistration {
    pub policy: String,
    pub birth: String,
    pub idea: String,
    pub seq: i64,
    pub created_ms: i64,
    pub source: String,
    pub approval: String,
    pub blueprint: String,
    pub inputs: String,
    pub tasks: String,
    pub manifest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<PhoneRegistrationEvidence>,
    // The authenticated route and project proof establish these two fields.
    #[serde(skip_serializing)]
    pub scope: String,
    #[serde(skip_serializing)]
    pub binding: String,
}

impl WorkflowRegistration {
    pub fn canonical_payload(&self, account: &str, project: &str) -> String {
        let version = if self.phone.is_some() {
            "workflow-phone-registration-v1"
        } else {
            "workflow-registration-v1"
        };
        let mut fields = vec![
            serde_json::json!(version),
            serde_json::json!(account),
            serde_json::json!(project),
            serde_json::json!(self.scope),
            serde_json::json!(self.binding),
            serde_json::json!(self.policy),
            serde_json::json!(self.birth),
            serde_json::json!(self.idea),
            serde_json::json!(self.seq),
            serde_json::json!(self.created_ms),
            serde_json::json!(self.source),
            serde_json::json!(self.approval),
            serde_json::json!(self.blueprint),
            serde_json::json!(self.inputs),
            serde_json::json!(self.tasks.split(',').collect::<Vec<_>>()),
        ];
        if let Some(phone) = &self.phone {
            fields.extend([
                serde_json::json!(phone.ticket),
                serde_json::json!(phone.seal),
            ]);
        }
        serde_json::Value::Array(fields).to_string()
    }
}
