use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use omochi_protocol::{read_frame, write_frame};
use omochi_transport::SecretKey;

#[test]
fn typed_owner_commands_match_the_existing_server_contract() {
    use omochi_downstream_core::ControlCommand;
    for value in [
        json!({"method":"gatewayPairStart","invitation":"link","name":"Gateway"}),
        json!({"method":"gatewayPairStatus","id":"job"}),
        json!({"method":"gatewayPairRetrySave","id":"job"}),
        json!({"method":"boardsList"}),
        json!({"method":"boardGet","id":"board"}),
        json!({"method":"boardCreate","value":{"name":"Board","panels":[]}}),
        json!({"method":"boardUpdate","id":"board","value":{"revision":1}}),
        json!({"method":"boardDelete","id":"board","value":{"revision":1}}),
        json!({"method":"presets"}),
        json!({"method":"connections"}),
        json!({"method":"sharing"}),
        json!({"method":"sharesList"}),
        json!({"method":"shareCreate","board_id":"board","permissions":{"interact":true,"editLayout":false}}),
        json!({"method":"shareRevoke","id":"share"}),
    ] {
        let typed: ControlCommand = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(typed).unwrap(), value);
    }
}

#[cfg(test)]
mod invitation_tests {
    use super::*;
    #[test]
    fn shared_invitation_fixture() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../spec/fixtures/hub-invitations.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            assert_eq!(
                Link::parse(case["input"].as_str().unwrap()).is_ok(),
                case["valid"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
        }
    }
    #[test]
    fn invitation_modes_and_secrets_are_checked() {
        let value = json!({"version":1,"hubId":SecretKey::generate().public().to_string(),"grantId":uuid::Uuid::nil().to_string(),"relayUrls":["https://relay.example/"],"mode":"owner","secret":"cd".repeat(32)});
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&value).unwrap());
        assert!(Link::parse(&format!("omochi://owner/{payload}")).is_ok());
        assert!(Link::parse(&format!("https://app.omochi.fyi/#owner:{payload}")).is_ok());
        assert!(Link::parse(&format!("omochi://share/{payload}")).is_err());
        assert!(Link::parse("omochi://owner/invalid").is_err());
    }
}

#[cfg(test)]
mod wire_tests {
    use super::*;

    async fn cancellation_fixture() -> (
        Arc<Client>,
        omochi_transport::Endpoint,
        omochi_transport::EndpointConnection,
        omochi_transport::SendStream,
        omochi_transport::RecvStream,
    ) {
        let server = omochi_transport::bind(SecretKey::generate(), true, None)
            .await
            .unwrap();
        server.set_alpns(vec![b"omochi/dashboard/2".to_vec()]);
        let endpoint = omochi_transport::bind(SecretKey::generate(), true, None)
            .await
            .unwrap();
        let link = Link {
            version: 1,
            hub_id: server.id().to_string(),
            relay_urls: vec!["https://relay.example/".into()],
            grant_id: uuid::Uuid::nil().to_string(),
            mode: Mode::Share,
            secret: "cd".repeat(32),
        };
        let (opened, peer) = tokio::join!(
            Client::open_at(&endpoint, &link, server.addr()),
            async {
                let connection = server.accept().await.unwrap().await.unwrap();
                let (mut tx, mut rx) = connection.accept_bi().await.unwrap();
                let _: Value = read_frame(&mut rx).await.unwrap().unwrap();
                write_frame(&mut tx, &json!({"kind":"welcome","board":{"id":"board","panels":[]},"permissions":{"interact":false,"editLayout":false}})).await.unwrap();
                (connection, tx, rx)
            }
        );
        let (connection, tx, rx, _) = opened.unwrap();
        let client = Arc::new(Client::default());
        *client.active.write().await = Some(Arc::new(Active {
            endpoint,
            connection,
            stream: AsyncMutex::new((tx, rx)),
            state: AsyncMutex::new(SessionState::new(Mode::Share, Default::default()).unwrap()),
            tokens: Mutex::default(),
            stop: CancellationToken::new(),
        }));
        (client, server, peer.0, peer.1, peer.2)
    }

    #[tokio::test]
    async fn cancelling_an_image_stops_only_its_stream_and_preserves_polling() {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let (client, server, peer, mut updates, mut acks) = cancellation_fixture().await;
            let store = Arc::new(CallbackStore::new());
            write_frame(&mut updates, &json!({"kind":"message","message":{"version":"1.0","createSurface":{"catalogId":"test","surfaceId":"node~counter/main"}},"lease":"lease-1","sequence":"1"})).await.unwrap();
            client.execute(Command::Next { ack: None }, store.clone(), CancellationToken::new()).await.unwrap();
            let lease = client.lease_token("lease-1").await.unwrap();
            for mime in ["audio/wav","video/webm","text/plain"] {
                let media=client.execute(Command::Rpc {value:Rpc::Media{lease:"lease-1".into(),uri:"https://example.com/demo".into()}},store.clone(),CancellationToken::new());
                let send=async {
                    let (mut tx,mut rx)=peer.accept_bi().await.unwrap();
                    let message:Value=read_frame(&mut rx).await.unwrap().unwrap();
                    assert_eq!(message["op"],"media");
                    assert_eq!(message["lease"],"lease-1");
                    for data in ["AQI=","Aw=="] {
                        write_frame(&mut tx,&json!({"kind":"mediaChunk","mime":mime,"data":data})).await.unwrap();
                    }
                    write_frame(&mut tx,&json!({"kind":"mediaEnd"})).await.unwrap();
                    tx.finish().unwrap();
                };
                let (result,_)=tokio::join!(media,send);
                if mime=="text/plain" {
                    assert!(result.is_err());
                } else {
                    assert_eq!(result.unwrap(),json!({"data":"AQID","mime":mime}));
                }
            }

            let polling = tokio::spawn({
                let client = client.clone();
                let store = store.clone();
                async move { client.execute(Command::Next { ack: Some("1".into()) }, store, CancellationToken::new()).await }
            });
            let ack: Value = read_frame(&mut acks).await.unwrap().unwrap();
            assert_eq!(ack, json!({"ack":"1"}));

            let cancel = CancellationToken::new();
            let image = tokio::spawn({
                let client = client.clone();
                let store = store.clone();
                let cancel = cancel.clone();
                async move { client.execute(Command::Rpc { value: Rpc::Image { lease: "lease-1".into(), uri: "image://counter/icon".into() } }, store, cancel).await }
            });
            let (image_reply, mut image_request) = peer.accept_bi().await.unwrap();
            let request: Value = read_frame(&mut image_request).await.unwrap().unwrap();
            assert_eq!(request["op"], "image");
            cancel.cancel();
            let error = image.await.unwrap().unwrap_err();
            assert_eq!(error.downcast_ref::<Fault>(), Some(&Fault::Cancelled));
            assert!(image_reply.stopped().await.unwrap().is_some());
            assert!(peer.close_reason().is_none());
            assert!(!lease.is_cancelled());
            assert!(!client.active.read().await.as_ref().unwrap().stop.is_cancelled());

            write_frame(&mut updates, &json!({"kind":"snapshotEnd","sequence":"2"})).await.unwrap();
            assert_eq!(polling.await.unwrap().unwrap()["kind"], "snapshotEnd");

            let ping = client.execute(Command::Rpc { value: Rpc::Ping {} }, store, CancellationToken::new());
            let reply = async {
                let (mut tx, mut rx) = peer.accept_bi().await.unwrap();
                let request: Value = read_frame(&mut rx).await.unwrap().unwrap();
                assert_eq!(request["op"], "ping");
                write_frame(&mut tx, &json!({"kind":"pong"})).await.unwrap();
                tx.finish().unwrap();
            };
            let (result, ()) = tokio::join!(ping, reply);
            assert_eq!(result.unwrap(), json!({"kind":"pong"}));
            client.close().await;
            server.close().await;
        }).await.unwrap();
    }

    #[tokio::test]
    async fn cancelling_poll_or_other_rpc_still_closes_the_session() {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            for command in [
                Command::Next { ack: None },
                Command::Rpc {
                    value: Rpc::Ping {},
                },
            ] {
                let (client, server, peer, _updates, _acks) = cancellation_fixture().await;
                let cancel = CancellationToken::new();
                let pending = tokio::spawn({
                    let client = client.clone();
                    let cancel = cancel.clone();
                    async move {
                        client
                            .execute(command, Arc::new(CallbackStore::new()), cancel)
                            .await
                    }
                });
                cancel.cancel();
                let error = pending.await.unwrap().unwrap_err();
                assert_eq!(error.downcast_ref::<Fault>(), Some(&Fault::Cancelled));
                assert!(client.active.read().await.is_none());
                peer.closed().await;
                server.close().await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn malformed_peer_json_is_a_terminal_protocol_fault() {
        let server = omochi_transport::bind(SecretKey::generate(), true, None)
            .await
            .unwrap();
        server.set_alpns(vec![b"omochi/owner/1".to_vec()]);
        let address = server.addr();
        let endpoint = omochi_transport::bind(SecretKey::generate(), true, None)
            .await
            .unwrap();
        let link = Link {
            version: 1,
            hub_id: server.id().to_string(),
            relay_urls: vec!["https://relay.example/".into()],
            grant_id: uuid::Uuid::nil().to_string(),
            mode: Mode::Owner,
            secret: "0".repeat(64),
        };
        let serving = tokio::spawn(async move {
            let connection = server.accept().await.unwrap().await.unwrap();
            let (mut tx, mut rx) = connection.accept_bi().await.unwrap();
            let _: Value = read_frame(&mut rx).await.unwrap().unwrap();
            tx.write_all(&[0, 0, 0, 1, b'{']).await.unwrap();
            tx.finish().unwrap();
            connection.closed().await;
            server.close().await;
        });
        let error = Client::open_at(&endpoint, &link, address)
            .await
            .err()
            .unwrap();
        assert_eq!(error.downcast_ref::<Fault>(), Some(&Fault::ProtocolError));
        assert!(!error.downcast_ref::<Fault>().unwrap().retryable());
        endpoint.close().await;
        serving.await.unwrap();
    }

    /// A real QUIC connection, using the same frames as the server implementation.
    #[tokio::test]
    async fn downstream_owner_welcome_and_control_over_quic() {
        let server = omochi_transport::bind(SecretKey::generate(), true, None)
            .await
            .unwrap();
        server.set_alpns(vec![b"omochi/owner/1".to_vec()]);
        let client = omochi_transport::bind(SecretKey::generate(), true, None)
            .await
            .unwrap();
        let address = server.addr();
        let server_task = tokio::spawn(async move {
            let connection = server.accept().await.unwrap().await.unwrap();
            let (mut tx, mut rx) = connection.accept_bi().await.unwrap();
            let hello: Value = read_frame(&mut rx).await.unwrap().unwrap();
            assert_eq!(
                hello,
                json!({"version":1,"grantId":uuid::Uuid::nil().to_string()})
            );
            write_frame(&mut tx, &json!({"kind":"ownerWelcome","services":[]}))
                .await
                .unwrap();
            let (mut reply, mut request) = connection.accept_bi().await.unwrap();
            let command: Value = read_frame(&mut request).await.unwrap().unwrap();
            assert_eq!(command["command"]["method"], "boardsList");
            write_frame(&mut reply, &json!({"kind":"result","value":[]}))
                .await
                .unwrap();
            reply.finish().unwrap();
            let _ = reply.stopped().await;
            connection.close(0u32.into(), b"done");
            server.close().await;
        });
        // Direct loopback avoids depending on external relay availability.
        let connection = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            client.connect(address, b"omochi/owner/1"),
        )
        .await
        .unwrap()
        .unwrap();
        let (mut tx, mut rx) = connection.open_bi().await.unwrap();
        write_frame(
            &mut tx,
            &json!({"version":1,"grantId":uuid::Uuid::nil().to_string()}),
        )
        .await
        .unwrap();
        let welcome: Value = read_frame(&mut rx).await.unwrap().unwrap();
        assert_eq!(welcome["kind"], "ownerWelcome");
        let active = Active {
            endpoint: client.clone(),
            connection,
            stream: AsyncMutex::new((tx, rx)),
            state: AsyncMutex::new(
                SessionState::new(
                    Mode::Owner,
                    omochi_downstream_core::Permissions {
                        interact: true,
                        edit_layout: true,
                    },
                )
                .unwrap(),
            ),
            tokens: Mutex::default(),
            stop: CancellationToken::new(),
        };
        let response = active
            .rpc(Rpc::Control {
                command: omochi_downstream_core::ControlCommand::BoardsList {},
            })
            .await
            .unwrap();
        assert_eq!(response, json!({"kind":"result","value":[]}));
        server_task.await.unwrap();
        client.close().await;
    }
    #[tokio::test]
    async fn leases_expire_on_deletion_and_ack_follows_application() {
        let server = omochi_transport::bind(SecretKey::generate(), true, None)
            .await
            .unwrap();
        server.set_alpns(vec![b"omochi/dashboard/2".to_vec()]);
        let endpoint = omochi_transport::bind(SecretKey::generate(), true, None)
            .await
            .unwrap();
        let address = server.addr();
        let link = Link {
            version: 1,
            hub_id: server.id().to_string(),
            relay_urls: vec!["https://relay.example/".into()],
            grant_id: uuid::Uuid::nil().to_string(),
            mode: Mode::Share,
            secret: "cd".repeat(32),
        };
        let serving = tokio::spawn(async move {
            let connection = server.accept().await.unwrap().await.unwrap();
            let (mut tx, mut rx) = connection.accept_bi().await.unwrap();
            let hello: Value = read_frame(&mut rx).await.unwrap().unwrap();
            assert_eq!(hello["secret"], "cd".repeat(32));
            write_frame(&mut tx,&json!({"kind":"welcome","board":{"id":"board","panels":[]},"permissions":{"interact":false,"editLayout":false}})).await.unwrap();
            for (sequence, message, lease) in [
                (
                    "1",
                    json!({"version":"1.0","createSurface":{"catalogId":"test","surfaceId":"node~counter/main"}}),
                    json!("lease-1"),
                ),
                (
                    "2",
                    json!({"version":"1.0","deleteSurface":{"surfaceId":"node~counter/main"}}),
                    Value::Null,
                ),
            ] {
                write_frame(
                    &mut tx,
                    &json!({"kind":"message","message":message,"lease":lease,"sequence":sequence}),
                )
                .await
                .unwrap();
                let ack: Value = read_frame(&mut rx).await.unwrap().unwrap();
                assert_eq!(ack, json!({"ack":sequence}));
            }
            write_frame(&mut tx, &json!({"kind":"snapshotEnd","sequence":"3"}))
                .await
                .unwrap();
            connection.closed().await;
            server.close().await;
        });
        let (connection, tx, rx, welcome) =
            Client::open_at(&endpoint, &link, address).await.unwrap();
        let client = Client::default();
        *client.active.write().await = Some(Arc::new(Active {
            endpoint,
            connection,
            stream: AsyncMutex::new((tx, rx)),
            state: AsyncMutex::new(
                SessionState::new(
                    Mode::Share,
                    serde_json::from_value(welcome["permissions"].clone()).unwrap(),
                )
                .unwrap(),
            ),
            tokens: Mutex::default(),
            stop: CancellationToken::new(),
        }));
        let store = Arc::new(CallbackStore::new());
        let frame = client
            .execute_inner(json!({"method":"next"}), store.clone())
            .await
            .unwrap();
        assert_eq!(frame["sequence"], "1");
        let token = client.lease_token("lease-1").await.unwrap();
        assert!(!token.is_cancelled());
        let denied = client
            .execute_inner(
                json!({"method":"rpc","value":{"op":"action","lease":"lease-1","message":{}}}),
                store.clone(),
            )
            .await
            .unwrap_err();
        assert_eq!(denied.to_string(), "NotAuthorized");
        client
            .execute_inner(json!({"method":"next","ack":"1"}), store.clone())
            .await
            .unwrap();
        assert!(token.is_cancelled());
        assert!(client.lease_token("lease-1").await.is_err());
        let frame = client
            .execute_inner(json!({"method":"next","ack":"2"}), store)
            .await
            .unwrap();
        assert_eq!(frame["kind"], "snapshotEnd");
        client.close().await;
        serving.await.unwrap();
    }
    #[test]
    fn stored_profile_never_recovers_from_corrupt_key() {
        let profile = Profile {
            version: 1,
            key: "corrupt".into(),
            records: vec![],
        };
        assert!(profile.key().is_err());
    }
}
