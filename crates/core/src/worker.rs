//! Events handled by the worker Lambda

use crate::Followup;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkerEvent {
    /// Sent by EventBridge Scheduler every minute; runs every module's `on_tick`
    Tick,
    /// A background job for one module, queued with `Ctx::defer` or `Ctx::enqueue`
    Job {
        module: String,
        payload: serde_json::Value,
        #[serde(default)]
        followup: Option<Followup>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduler_input_parses_as_tick() {
        // Must match the schedule's Input in template.yaml
        let event: WorkerEvent = serde_json::from_str(r#"{"kind":"tick"}"#).unwrap();
        assert!(matches!(event, WorkerEvent::Tick));
    }

    #[test]
    fn job_round_trips() {
        let event = WorkerEvent::Job {
            module: "checkin".into(),
            payload: serde_json::json!({"guild_id": 1}),
            followup: Some(Followup { application_id: 2, token: "t".into() }),
        };
        let back: WorkerEvent = serde_json::from_str(&serde_json::to_string(&event).unwrap()).unwrap();
        match back {
            WorkerEvent::Job { module, payload, followup } => {
                assert_eq!(module, "checkin");
                assert_eq!(payload["guild_id"], 1);
                assert_eq!(followup.unwrap().token, "t");
            }
            _ => panic!("expected job"),
        }
    }
}
