#[spacetimedb::table(accessor = pkg_test_fixture_log)]
pub struct Log {
    #[primary_key]
    pub id: u32,
}
