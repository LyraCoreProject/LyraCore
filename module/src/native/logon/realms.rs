use super::super::directory::game_character_directory;
use super::*;
use crate::helpers::require_operator;
use std::net::Ipv4Addr;

#[table(accessor = game_realm_list_settings)]
struct Settings {
    #[primary_key]
    id: u8,
    local_realm: u8,
    refresh_seconds: u32,
}

#[table(accessor = game_realm_publication)]
struct Publication {
    #[primary_key]
    id: u8,
    local_ip: String,
    prefix: u8,
    builds: Vec<u32>,
    min_security: u8,
}

#[table(accessor = game_realm_membership)]
struct Membership {
    #[primary_key]
    key: u128,
    count: u8,
    security: u8,
}

#[table(accessor = game_realm_list_snapshot)]
struct Snapshot {
    #[primary_key]
    id: u8,
    refresh_at: i64,
    local_realm: u8,
    realms: Vec<crate::config::Realm>,
    rules: Vec<Publication>,
}

crate::outside_table_catalog!(
    game_realm_list_settings,
    game_realm_publication,
    game_realm_membership,
    game_realm_list_snapshot
);

#[reducer]
pub fn configure_realm_list(
    ctx: &ReducerContext,
    local_realm: u8,
    refresh_seconds: u32,
) -> Result<(), String> {
    require_operator(ctx)?;
    ctx.db
        .game_realm()
        .id()
        .find(local_realm)
        .ok_or("unknown local Realm")?;
    let settings = ctx.db.game_realm_list_settings();
    settings.id().delete(0);
    settings.insert(Settings {
        id: 0,
        local_realm,
        refresh_seconds,
    });
    refresh(ctx);
    Ok(())
}

#[reducer]
pub fn configure_realm_publication(
    ctx: &ReducerContext,
    id: u8,
    local_ip: String,
    prefix: u8,
    builds: Vec<u32>,
    min_security: u8,
) -> Result<(), String> {
    require_operator(ctx)?;
    ctx.db.game_realm().id().find(id).ok_or("unknown Realm")?;
    if prefix > 32 || (!local_ip.is_empty() && local_ip.parse::<Ipv4Addr>().is_err()) {
        return Err("invalid local IPv4 network".into());
    }
    let rules = ctx.db.game_realm_publication();
    rules.id().delete(id);
    rules.insert(Publication {
        id,
        local_ip,
        prefix,
        builds,
        min_security,
    });
    Ok(())
}

fn key(account: u64, realm: u8) -> u128 {
    u128::from(account) << 8 | u128::from(realm)
}

#[reducer]
pub fn set_external_realm_membership(
    ctx: &ReducerContext,
    account: u64,
    realm: u8,
    count: u8,
    security: u8,
) -> Result<(), String> {
    require_operator(ctx)?;
    ctx.db
        .game_realm()
        .id()
        .find(realm)
        .ok_or("unknown Realm")?;
    let members = ctx.db.game_realm_membership();
    let key = key(account, realm);
    members.key().delete(key);
    members.insert(Membership {
        key,
        count,
        security,
    });
    Ok(())
}

fn deadline(now: i64, seconds: u32) -> i64 {
    if seconds == 0 {
        i64::MAX
    } else {
        now.saturating_add(i64::from(seconds) * 1_000_000)
    }
}

pub(crate) fn refresh(ctx: &ReducerContext) {
    let settings = ctx
        .db
        .game_realm_list_settings()
        .id()
        .find(0)
        .unwrap_or(Settings {
            id: 0,
            local_realm: 1,
            refresh_seconds: 20,
        });
    let snapshots = ctx.db.game_realm_list_snapshot();
    snapshots.id().delete(0);
    snapshots.insert(Snapshot {
        id: 0,
        refresh_at: deadline(
            crate::time::now(ctx).to_micros_since_unix_epoch(),
            settings.refresh_seconds,
        ),
        local_realm: settings.local_realm,
        realms: ctx.db.game_realm().iter().collect(),
        rules: ctx.db.game_realm_publication().iter().collect(),
    });
}

fn personalize(row: &mut crate::config::Realm, rule: &Publication, peer: &str, security: u8) {
    if !rule.builds.contains(&5875) || security < rule.min_security {
        row.flags |= 2;
    }
    if let (Ok(client), Ok(local), Some((_, port))) = (
        peer.parse::<Ipv4Addr>(),
        rule.local_ip.parse::<Ipv4Addr>(),
        row.address.rsplit_once(':'),
    ) {
        if (u32::from(client) ^ u32::from(local)).leading_zeros() >= u32::from(rule.prefix) {
            row.address = format!("{local}:{port}");
        }
    }
}

pub(super) fn list(ctx: &ReducerContext, account: u64, level: u8, peer: &str) -> Vec<Realm> {
    let snapshots = ctx.db.game_realm_list_snapshot();
    let snapshot = match snapshots.id().find(0) {
        Some(s) if crate::time::now(ctx).to_micros_since_unix_epoch() < s.refresh_at => s,
        _ => {
            refresh(ctx);
            snapshots.id().find(0).expect("just refreshed")
        }
    };
    classic_realms(snapshot.realms.into_iter(), |row| {
        let (count, security) = if row.id == snapshot.local_realm {
            let n = if crate::peer::world_shard(ctx).is_some() {
                ctx.db
                    .game_character_directory()
                    .by_account()
                    .filter(account)
                    .count()
            } else {
                ctx.db.game_character().by_account().filter(account).count()
            };
            (n.min(255) as u8, level)
        } else {
            ctx.db
                .game_realm_membership()
                .key()
                .find(key(account, row.id))
                .map_or((0, 0), |m| (m.count, m.security))
        };
        if let Some(rule) = snapshot.rules.iter().find(|r| r.id == row.id) {
            personalize(row, rule, peer, security);
        }
        count
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(id: u8) -> crate::config::Realm {
        crate::config::Realm {
            id,
            name: id.to_string(),
            address: "example.org:8085".into(),
            flags: 4,
            realm_type: 0,
            population: 0.,
            timezone: 0,
        }
    }
    fn rule() -> Publication {
        Publication {
            id: 1,
            local_ip: "192.168.1.129".into(),
            prefix: 25,
            builds: vec![5875],
            min_security: 2,
        }
    }
    #[test]
    fn realm_counts_follow_the_account_and_realm_pair() {
        assert_ne!(key(u64::MAX, 1), key(u64::MAX, 2));
        assert_ne!(key(1, 2), key(2, 2));
        let rows = classic_realms([row(2), row(1)].into_iter(), |r| r.id * 3);
        assert_eq!(rows[0].number_of_characters_on_realm, 3);
        assert_eq!(rows[1].number_of_characters_on_realm, 6);
    }
    #[test]
    fn build_and_security_gate_the_classic_offline_flag() {
        for (builds, level, flags) in [(vec![5875], 1, 6), (vec![6005], 2, 6), (vec![5875], 2, 4)] {
            let mut r = row(1);
            personalize(&mut r, &Publication { builds, ..rule() }, "::1", level);
            assert_eq!(r.flags, flags);
        }
    }
    #[test]
    fn only_local_ipv4_clients_receive_the_private_endpoint() {
        for (peer, expected) in [
            ("192.168.1.128", "192.168.1.129:8085"),
            ("192.168.1.127", "example.org:8085"),
            ("::1", "example.org:8085"),
        ] {
            let mut r = row(1);
            personalize(&mut r, &rule(), peer, 2);
            assert_eq!(r.address, expected);
        }
    }
    #[test]
    fn realm_refresh_uses_seconds_and_zero_freezes_the_startup_list() {
        assert_eq!(deadline(15, 20), 20_000_015);
        assert_eq!(deadline(15, 0), i64::MAX);
    }
}
