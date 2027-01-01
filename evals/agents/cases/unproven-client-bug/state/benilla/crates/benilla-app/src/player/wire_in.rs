// …
            // No transport carried through: a world pose, and any ride is stale.
            player.ride = None;
            player.pos = wow_to_bevy(w.position);
            player.face_yaw = w.orientation;
            player.model_yaw = w.orientation; // the body snaps too, no chase
            cam.yaw = w.orientation;
            player.settling = true; // hold (gravity off) until the new map's ground streams in
            player.settle_since = time.elapsed_secs();
            player.settle_deadline = time.elapsed_secs() + SETTLE_TIMEOUT;
            // The physics world is still the old map's until the streamer swaps it.
            player.world_stale = true;
        }
        player.move_flags = 0;
        player.airborne_since = None; // a snap ends any jump arc (no phantom FALL_LAND)
        commands.insert_resource(CurrentMap(w.map_id));
        if w.needs_ack {
            if riding {
                // A riding crossing never settles, so it acks now.
                let _ = net_cmds.0.send(ClientCommand::WorldportAck);
                info!(
                    "worldport: mapId {} @ {:?} (riding, boat-local pose, acked)",
// …
