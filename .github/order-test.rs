    #[test]
    fn a_turn_cannot_pass_the_modules_first_step_after_a_permit() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let (mover, _receiver) = feed.register(CONNECTION).unwrap();
        let mut info = [0; 28];
        info[0] = 1;
        info[4] = 42;

        // SET_ACTIVE_MOVER committed. Its permit has not reached the Feed yet.
        assert!(!mover.relay(0xb5, &info));
        let mut start = movement(2, SUBJECT, 0xb5);
        start.body = [vec![1, SUBJECT as u8], info.to_vec()].concat();
        let committed = transaction(start);
        permit(&feed, CONNECTION, SUBJECT, true);

        // The next relay pass runs before the Feed gets the step's commit.
        info[4] += 1;
        let local = mover.relay(0xda, &info);
        feed.flush_relays();
        feed.apply(committed).unwrap();
        if !local {
            let mut turn = movement(3, SUBJECT, 0xda);
            turn.body = [vec![1, SUBJECT as u8], info.to_vec()].concat();
            feed.apply(transaction(turn)).unwrap();
        }
        let delivered: Vec<_> = take(&deliveries)
            .unwrap()
            .packets
            .iter()
            .map(|p| (p.opcode.unwrap(), p.body[6]))
            .collect();
        assert_eq!(delivered, [(0xb5, 42), (0xda, 43)]);
    }
