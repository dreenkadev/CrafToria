pub mod adapter;
pub mod discord;
pub mod manager;
pub mod models;
pub mod notifications;
pub mod telegram;
pub mod whatsapp;

pub use adapter::{ChannelAdapter, chunk_text_utf8};
pub use discord::{DiscordAdapter, verify_discord_ed25519};
pub use manager::{ChannelIngressOutcome, ChannelManager, ChannelManagerDeps, InboundDispatch};
pub use models::{
    ChannelConfig, ChannelConnectionRecord, ChannelDeliveryReceipt, ChannelHealthReport,
    ChannelInboundMedia, ChannelMode, ChannelType, CreateChannelInput, CreateNotificationInput,
    InboundChannelMessage, NotificationPreferences, NotificationRecord, OutboundChannelMessage,
    UpdateChannelInput, WebhookIngressContext, WebhookVerificationOutcome,
};
pub use notifications::{ChannelNotificationAlert, NotificationService};
pub use telegram::TelegramAdapter;
pub use whatsapp::WhatsappAdapter;
