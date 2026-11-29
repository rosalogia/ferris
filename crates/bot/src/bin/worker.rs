//! Lambda for background work: run every minute by EventBridge Scheduler for module ticks, and
//! invoked asynchronously for jobs queued by modules.

use ferris_core::{worker::WorkerEvent, Bot, Services};
use lambda_runtime::{run, service_fn, Error, LambdaEvent};

#[tokio::main]
async fn main() -> Result<(), Error> {
    lambda_runtime::tracing::init_default_subscriber();

    let bot = Bot::new(ferris_bot::registry()?, Services::from_env().await?);

    run(service_fn(|event: LambdaEvent<WorkerEvent>| async {
        bot.handle_worker_event(event.payload).await
    }))
    .await
}
