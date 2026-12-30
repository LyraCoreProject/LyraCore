    #[test]
    fn count_turns_on_the_first_step_and_in_steady_motion() {
        let mut turns = 0;
        let mut waiting = 0;
        let mut later = 0;
        let mut host = 0;
        for _ in 0..301 {
            let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
            let (mover, _receiver) = feed.register(CONNECTION).unwrap();
            feed.3.publish(Some(CONNECTION));
            let step = relayed(0xb5, 1);
            assert!(!mover.relay(0xb5, &step.body[2..]));
            feed.3.publish(Some(CONNECTION));
            permit(&feed, CONNECTION, SUBJECT, true);
            // Force every start to cross the permit. Then turn every fourth half-second step.
            for i in 0..60 {
                let t = 1 + 2 * i;
                if i != 0 {
                    assert!(mover.relay(0xee, &relayed(0xee, t).body[2..]));
                }
                if i % 4 == 0 {
                    turns += 1;
                    host += usize::from(mover.relay(0xda, &relayed(0xda, t + 1).body[2..]));
                }
                feed.flush_relays();
                if i % 4 == 0 && take(&deliveries).is_none() {
                    waiting += 1;
                    later += usize::from(i != 0);
                }
                if i == 0 {
                    feed.apply(transaction(relayed(0xb5, 1))).unwrap();
                    feed.flush_relays();
                    assert_eq!(observed(&deliveries), [(0xb5, 1), (0xda, 2)]);
                } else if i % 4 != 0 {
                    assert!(take(&deliveries).is_some());
                }
            }
        }
        println!("turns={turns} host={host} waited={waiting} waited_after_start={later}");
        assert_eq!((turns, host, waiting, later), (4515, 4515, 301, 0));
    }
