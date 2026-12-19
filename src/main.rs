mod commands;
mod config;
mod db;
mod discord;
mod poll;
mod scheduler;
mod tally;
mod ui;
mod week;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use poise::serenity_prelude as serenity;
use poise::CreateReply;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

/// Shared state handed to every command and event.
#[derive(Clone)]
pub struct Data {
    pub db: sqlx::SqlitePool,
    pub config: Arc<config::Config>,
    /// Serializes evaluation so concurrent answers can't double-confirm.
    pub lock: Arc<tokio::sync::Mutex<()>>,
    /// Serializes read-modify-write of answers (game pickers edit one day at a time).
    pub answer_lock: Arc<tokio::sync::Mutex<()>>,
    /// Game answers waiting to be posted, keyed by (poll, user): a generation
    /// counter and the answer from before the burst of changes.
    pub pending: Arc<Mutex<PendingAnswers>>,
}

/// (poll, user) → (generation, answer before the burst).
pub type PendingAnswers = HashMap<(i64, u64), (u64, Option<Vec<tally::Slot>>)>;

pub type Error = anyhow::Error;
pub type Context<'a> = poise::Context<'a, Data, Error>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,serenity=warn")),
        )
        .init();

    let config = Arc::new(config::Config::from_env()?);
    let db = db::connect(&config.database_url).await?;
    let data = Data {
        db,
        config: config.clone(),
        lock: Arc::default(),
        answer_lock: Arc::default(),
        pending: Arc::default(),
    };
    let dev_guild = config.dev_guild;

    let framework = poise::Framework::builder()
        .options(poise::FrameworkOptions {
            commands: vec![commands::bool_cmd(), commands::game_cmd()],
            on_error: |err| Box::pin(on_error(err)),
            event_handler: |ctx, event, framework, data| {
                Box::pin(event_handler(ctx, event, framework, data))
            },
            ..Default::default()
        })
        .setup(move |ctx, ready, framework| {
            Box::pin(async move {
                let commands = &framework.options().commands;
                match dev_guild {
                    Some(guild) => poise::builtins::register_in_guild(ctx, commands, guild).await?,
                    None => poise::builtins::register_globally(ctx, commands).await?,
                }
                ctx.set_activity(Some(serenity::ActivityData::watching("for the next bool")));
                info!("{} is ready to bool", ready.user.name);
                tokio::spawn(scheduler::run(ctx.http.clone(), data.clone()));
                Ok(data)
            })
        })
        .build();

    let intents = serenity::GatewayIntents::GUILDS | serenity::GatewayIntents::GUILD_MEMBERS;
    let mut client = serenity::ClientBuilder::new(&config.token, intents)
        .framework(framework)
        .await?;
    client.start().await?;
    Ok(())
}

async fn event_handler(
    ctx: &serenity::Context,
    event: &serenity::FullEvent,
    _framework: poise::FrameworkContext<'_, Data, Error>,
    data: &Data,
) -> Result<(), Error> {
    if let serenity::FullEvent::InteractionCreate {
        interaction: serenity::Interaction::Component(component),
    } = event
    {
        if let Err(e) = poll::handle_component(ctx.http.clone(), data, component).await {
            error!(error = %e, custom_id = %component.data.custom_id, "component interaction failed");
        }
    }
    Ok(())
}

async fn on_error(err: poise::FrameworkError<'_, Data, Error>) {
    match err {
        poise::FrameworkError::Command { error, ctx, .. } => {
            error!(command = %ctx.command().qualified_name, error = %error, "command failed");
            let _ = ctx
                .send(CreateReply::default().content(format!("⚠️ {error}")).ephemeral(true))
                .await;
        }
        poise::FrameworkError::CommandCheckFailed { error, ctx, .. } => {
            if let Some(error) = error {
                error!(error = %error, "command check errored");
            }
            let text = if ctx.command().qualified_name.starts_with("game") {
                "🔒 Only members with that game's role can do that.".to_string()
            } else {
                format!(
                    "🔒 Only members with the **{}** role can do that.",
                    ctx.data().config.role_name
                )
            };
            let _ = ctx
                .send(CreateReply::default().content(text).ephemeral(true))
                .await;
        }
        other => {
            if let Err(e) = poise::builtins::on_error(other).await {
                error!(error = %e, "error while handling an error");
            }
        }
    }
}
