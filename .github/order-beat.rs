    #[tokio::test(start_paused = true)]
    async fn a_turn_after_92_microseconds_cannot_pass_the_step_at_either_listener() {
        use tokio::time::{advance, Instant};
        for busy in [false, true] {
            let (feed, _viewer, mut first) = granted_feed(&[SUBJECT]);
            let (_other, mut second) = feed.register(OTHER_VIEWER).unwrap();
            feed.3.publish(None);
            feed.apply(transaction(row(
                2, grant(2, OTHER_VIEWER, SUBJECT).audience, None, Vec::new()
            ))).unwrap();
            take(&second).unwrap();
            let (mover, _receiver) = feed.register(CONNECTION).unwrap();
            let mut gate = super::super::motion::Mover::default();
            feed.lock().busy = busy;
            feed.3.publish(Some(CONNECTION));
            let mut start = relayed(0xb5, 0);
            let mut turn = relayed(0xda, 0);
            start.body[6..10].copy_from_slice(&892300044u32.to_le_bytes());
            turn.body[6..10].copy_from_slice(&892300046u32.to_le_bytes());
            let at = Instant::now();
            let step = super::super::motion::pose(0xb5, &start.body[2..]).unwrap();
            assert!(gate.follows(&step));
            assert!(!mover.relay(step.opcode(), &start.body[2..]));
            gate.accept(step, at.into_std());
            feed.3.publish(Some(CONNECTION));
            permit(&feed, CONNECTION, SUBJECT, true);

            let gap = Duration::from_nanos(92_016);
            advance(gap).await;
            assert_eq!(at.elapsed(), gap);
            let facing = super::super::motion::pose(0xda, &turn.body[2..]).unwrap();
            assert!(gate.follows(&facing));
            assert!(mover.relay(facing.opcode(), &turn.body[2..]));

            // A relay pass runs in the gap before the Feed gets the step.
            let sending = tokio::spawn(send_relays(feed.clone(), move || busy));
            feed.2.notify_one();
            tokio::task::yield_now().await;
            assert!(take(&first).is_none() && take(&second).is_none());
            assert!(feed.lock().relays.is_empty());
            feed.queue_commit(transaction(start), Some(CONNECTION)).unwrap();
            feed.flush_ready();
            for listener in [&mut first, &mut second] {
                let mut seen = Vec::new();
                while seen.len() < 2 {
                    let mut line = None;
                    let delivery = tokio::time::timeout(Duration::from_secs(1), listener.recv(&mut line))
                        .await.unwrap().unwrap();
                    for packet in delivery.packets {
                        let stamp = u32::from_le_bytes(packet.body[6..10].try_into().unwrap());
                        seen.push((packet.opcode.unwrap(), stamp));
                    }
                }
                assert_eq!(seen, [(0xb5, 892300044), (0xda, 892300046)]);
                println!("busy={busy} gap_ns={} listener={seen:?}", gap.as_nanos());
            }
            sending.abort();
        }
    }
