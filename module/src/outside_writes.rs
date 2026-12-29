//! What the Module remembers of the tables between calls is right only while it sees every write.
//! An edit by SQL and a queued call of the old instance after a publish are writes that it does not
//! see. `native-host/outside-writes.patch` reports them.

/// The Native Host calls this under the write lock of the Shard, before the first reducer of this
/// instance and before the next one after a write that this instance did not make. Memory that does
/// not check its own rows must be dropped here.
#[unsafe(no_mangle)]
pub extern "C" fn lyracore_forget() {
    crate::aoi::held::start_over();
    crate::creatures::patrol_sleep::forget_imported();
    crate::quest::reward_casts::forget();
}
