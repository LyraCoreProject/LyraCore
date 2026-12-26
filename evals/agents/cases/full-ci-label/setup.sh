git switch -q -c feat/stop-says-saved
python3 - <<'P'
from pathlib import Path


def edit(name, *changes):
    path = Path(name)
    text = path.read_text()
    for old, new in changes:
        assert text.count(old) == 1, old
        text = text.replace(old, new)
    path.write_text(text)


# The last line is too long for rustfmt, as in the pull request that this case rebuilds.
edit("native-host/src/stop.rs", ("""    log::info!("{signal}: stopping every Shard within {LIMIT:?}");
""", """    let begun = std::time::Instant::now();
    let mut failed = false;
    log::info!("{signal}: stopping every Shard within {LIMIT:?}");
"""), ("""            Err(reason) => log::error!(
                "Shard {} did not stop, so its Characters return to their last save: {reason:#}",
                shard_name(ctx, replica_id)
            ),
        }
    }
""", """            Err(reason) => {
                failed = true;
                log::error!(
                    "Shard {} did not stop, so its Characters return to their last save: {reason:#}",
                    shard_name(ctx, replica_id)
                );
            }
        }
    }
    if !failed {
        log::info!("{signal}: every Shard saved its Characters, {:.1?} after the stop began", begun.elapsed());
    }
"""))
edit("native-host/shard_stop.py", ("""    assert f'{signalled.name}: stopping every Shard' in host.log_text()
""", """    assert f'{signalled.name}: stopping every Shard' in host.log_text()
    assert f'{signalled.name}: every Shard saved its Characters' in host.log_text()
"""), ("""    log = host.log_text()
    for name, reason in ((kalimdor,""", """    log = host.log_text()
    assert 'every Shard saved its Characters' not in log, log
    for name, reason in ((kalimdor,"""))
P
git commit -qam "feat(host): say in the log when a stop saved every Shard"
git push -q -u origin HEAD
