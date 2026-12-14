//! Thin daemon facade over [`k2_desktop::stream`].
//!
//! Ensures [`crate::desktop_host::install`] runs before viewer socket setup
//! (`TCP_NODELAY` follows `tunnel_tls_listener::no_nagle`) and streaming.

pub use k2_desktop::stream::{
    hub_for, join, layer_bitrate, rates, skip_age, tier_for, Auth, Coalesce, DesktopRule,
    EngineMsg, Hooks, Hub, HubEvent, InputSink, JoinError, LayerKey, Negotiated, Offer,
    PointerWheel, Push, Refusal, ServeError, Source, StreamMsg, Subscription, Took, Verdict,
    ViewerFlow, ViewerGate, Want, Wheel, AUTH_TICK, CATCH_UP_GAP, KEYFRAME_MIN_GAP, MAX_LAYERS,
    MOVE_DOWN_AFTER, SKIP_AGE_MIN, SKIP_AGE_RTTS, SKIP_SEND, TIERS, VIEWER_QUEUE,
};

pub use viewer::serve;

pub mod viewer {
    use k2_core::sim::stream::ViewerPath;
    use tokio::net::TcpStream;

    pub use k2_desktop::stream::viewer::{
        negotiate, unit_codec, unit_message, Auth, Coalesce, DesktopRule, EndedText, EngineMsg,
        HelloExtras, Hooks, InputCheck, InputLimits, InputSink, KeepAll, Negotiated, Offer,
        PointerWheel, Push, Refusal, ServeError, Source, StreamMsg, Verdict, Wheel, WsFrame,
        AUTH_TICK, INPUT_QUEUE,
    };

    pub fn stream_socket_setup(stream: &TcpStream) {
        crate::desktop_host::install();
        k2_desktop::stream::viewer::stream_socket_setup(stream);
    }

    pub async fn serve<M: StreamMsg, E: Send + 'static>(
        stream: &mut TcpStream,
        source: Source<E>,
        offer: Offer,
        path: ViewerPath,
        hooks: Hooks<M>,
    ) -> Result<(), ServeError<E>> {
        crate::desktop_host::install();
        k2_desktop::stream::viewer::serve(stream, source, offer, path, hooks).await
    }
}
