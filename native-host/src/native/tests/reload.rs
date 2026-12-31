use super::*;

#[test]
#[ignore = "requires native-module cdylib"]
fn a_waiting_call_of_a_removed_reducer_fails_and_the_shard_stays_open() -> Result<()> {
    let shard = Shard::new()?;
    let _entered = shard.runtime.enter();
    let (client, mut rx) = shard.client();
    // Another name keeps the numbers of the other reducers.
    let next = shard.with_other_reducers(|reducers| {
        let mut reducers = reducers.iter_mut();
        let put = reducers.find(|reducer| &*reducer.source_name == "put");
        put.unwrap().source_name = "put_again".into();
    })?;
    let answer = shard.runtime.block_on(async {
        let (busy, decision) = std::sync::mpsc::channel();
        shard.actor.run_last(decision, |_| ()).await?;
        let mut reload = std::pin::pin!(shard.actor.run(move |writer| *writer = next));
        assert!(futures::poll!(reload.as_mut()).is_pending());
        let args = FunctionArgs::Bsatn(5u32.to_le_bytes().to_vec().into());
        let caller = Identity::ZERO;
        shard
            .host
            .enqueue_reducer(caller, None, Some(client), Some(4), None, "put", args)
            .await?;
        drop(busy);
        reload.await?;
        anyhow::Ok(timeout(Duration::from_secs(5), rx.recv()).await?)
    })?;
    let Some(OutboundMessage::V2(v2::ServerMessage::ReducerResult(answer))) = answer else {
        panic!("{answer:?}")
    };
    assert_eq!(answer.request_id, 4);
    let v2::ReducerOutcome::InternalError(error) = answer.result else {
        panic!("{:?}", answer.result)
    };
    assert_eq!(&*error, "no such reducer");
    assert!(shard.engine_rows("saved").is_empty());
    shard.call("notice", None)
}
