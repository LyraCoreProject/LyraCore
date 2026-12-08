# Playing from another machine

`lyracore dev up` listens on `127.0.0.1` only, so a client on another machine cannot reach it.
`--lan` binds the logon and world listeners to one of this machine's private addresses.

```bash
lyracore dev down                       # listener addresses change only on a restart
lyracore dev up --lan 192.168.1.50      # find yours with `ip addr` (Linux) or `ifconfig` (macOS)
```

```text
✓ dev stack is up.
  LAN mode: clients on this network use realmlist 192.168.1.50. SpacetimeDB stays on
  127.0.0.1 — only the logon and world ports are reachable from the LAN.
```

On the client machine, `realmlist.wtf` becomes:

```text
set realmlist "192.168.1.50"
```

`--lan` does two things. It binds logon `3724` and world `8085` to the address, and it makes the
realm list advertise that address. Without the second, a client on another machine logs in and is
then told to open its world connection to its own `127.0.0.1`.

- The HTTP endpoint stays on `127.0.0.1:3000` in every mode.
- Only private addresses are accepted: `10.0.0.0/8`, `172.16.0.0/12` and `192.168.0.0/16`. A
  public address or `0.0.0.0` is refused:

  ```text
  lyracore: --lan refuses 0.0.0.0: it is not a private-LAN address. ...
  ```

- Ports `3724` and `8085` must be open between the two machines.

Use `--lan` only on a network you trust. It is not a way to host a server.

## Security

Never expose ports 3000, 3724 or 8085 to the internet, and never port-forward them.

- **Port 3000 is an administrative endpoint.** Game clients never use it. A local Realm is
  published with `debug_reducers`, and debug operations can change Character and world state, so
  this endpoint must stay private.
- **There is no TLS.** The logon exchange is the client's original SRP6 from 2004, unencrypted.
- **The logon port has only the Logon Limiter.** It allows three attempts a
  connection, ten failed logons an address each minute, and eight open logon connections an
  address. The session key stored at logon expires after one hour and then refuses new world
  handshakes; World Sessions already open continue.

Running a Realm for real players is separate hardening work: a build without debug reducers, a
firewalled port 3000, denial-of-service guards, the realm address, launch order and backups.
`lyracore dev up` gives you none of it. [danger-zones.md](./danger-zones.md) records the
deployment requirements.
