use futures_util::StreamExt;
use omochi_plugin::Connection;
use tokio::io::duplex;
use tokio_util::codec::{FramedRead, LinesCodec};

#[tokio::test]
async fn delivers_only_1_0_actions() {
    let (_plugin_output, reader) = duplex(1024);
    let (writer, plugin_input) = duplex(1024);
    let connection = Connection::attach(reader, writer, || {});
    let mut input = FramedRead::new(plugin_input, LinesCodec::new());
    for version in ["v0.9", "v0.9.1"] {
        let action = serde_json::json!({"version":version,"action":{"name":"run"}});
        assert!(connection.send_action(&action).is_err());
    }
    {
        let action = serde_json::json!({"version":"1.0","action":{"name":"run"}});
        connection.send_action(&action).unwrap();
        assert_eq!(input.next().await.unwrap().unwrap(), action.to_string());
    }
}
