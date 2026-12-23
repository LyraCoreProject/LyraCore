# Playing from another machine

Without `--lan`, a Realm listens on `127.0.0.1` only, so a client on another machine cannot reach it.
`--lan` binds the logon and world listeners to one of this machine's private addresses.

In the project folder of a Release:

```bash
lyracore stop                           # listener addresses change only on a restart
lyracore start --lan 192.168.1.50       # find yours with `ip addr` (Linux) or `ifconfig` (macOS)
```

In a Source Checkout:

```bash
lyracore dev down
lyracore dev up --lan 192.168.1.50
```

When the Realm is ready, the start prints its address and the folder that holds its data:

```text
Native Realm is ready on 192.168.1.50. State: /home/you/my-realm/.lyracore/native-data
```

Give `--lan` at every start. Without it, the Realm listens on `127.0.0.1` again. If a
[systemd service](./quickstart-release.md#keep-the-realm-running) starts your Realm, add
`--lan 192.168.1.50` to its `ExecStart` line. Then run `systemctl --user daemon-reload` and restart the
service.

On every client machine, `realmlist.wtf` becomes:

```text
set realmlist "192.168.1.50"
```

A client on the Realm's own machine needs this address too. With `--lan`, the game ports do not answer
on `127.0.0.1`.

`--lan` does two things. It binds logon `3724` and world `8085` to the address, and it makes the
realm list advertise that address. Without the second, a client on another machine logs in and is
then told to open its world connection to its own `127.0.0.1`.

- The HTTP endpoint stays on `127.0.0.1` in every mode, on port 3000 unless you chose another one with
  `lyracore init --http-port`.
- Only private addresses are accepted: `10.0.0.0/8`, `172.16.0.0/12` and `192.168.0.0/16`. A
  public address or `0.0.0.0` is refused:

  ```text
  lyracore: --lan refuses 0.0.0.0: it is not a private-LAN address. ...
  ```

- Ports `3724` and `8085` must be open between the two machines.
- On WSL2, `--lan` needs mirrored networking, so that Ubuntu has the PC's own LAN address. The
  [Windows guide](./windows.md#the-client-says-unable-to-connect) shows the setting. We have not tested
  this.

Use `--lan` only on a network you trust. It is not a way to host a server.

## Security

A LAN Realm is for people you trust. Never expose ports 3000, 3724 or 8085 to the internet, and never
port-forward them. If you chose another HTTP port, the same applies to it.

**The HTTP port, 3000 by default,** is for the Operator. Game clients never use it.

- It listens on `127.0.0.1` only, with `--lan` too.
- It refuses a request that the browser marks as coming from a web page on another site, and requests
  that are not addressed to `localhost`, a loopback address or the address it listens on. Browsers do
  not mark a plain `GET`, such as one for an image. The port answers it, but the page cannot read the
  answer.
- Only the Operator can create a database through it.
- Debug commands are still compiled into every alpha. They can change Characters and the world, and
  each one requires the Operator's identity.
  A Package that contains Rust can add commands of its own. Core does not check those, so read
  them before you run a Source Checkout or build a Custom Release with such a Package.
- Other programs and users on the same machine can still connect to it. Run the Realm on a machine
  whose users you trust.

**The Operator's credentials** are in the project folder, in `.lyracore`. The CLI creates that folder
so that only your user can open it, and `lyracore start` corrects an older folder. If it cannot, it
prints a warning and starts anyway. The folder also holds the Realm's data. Do not share it or put it
where others can read it.

**The logon and world ports, 3724 and 8085,** are for players.

- **There is no TLS.** The logon exchange is the client's original SRP6 from 2004. After logon only
  the packet headers are encrypted, so others on the network can read chat and mail.
- **Logons are limited.** The Logon Limiter allows three attempts a connection, ten failed
  logons an address each minute, and eight open logon connections an address. The Session key stored
  at logon expires after one hour and then refuses new world handshakes. World Sessions already open
  continue.
- **Players are otherwise not limited, except in chat.** One player who sends too many requests can
  slow the Realm for everyone.
- **Movement is trusted.** The Module does not refuse or correct movement that looks impossible. It
  notes it in a table for about a second and keeps no log. A modified client can cheat.

**Accounts** have these rights when you create them:

- No Account has GM commands until you grant them with `lyracore character gm NAME true`. NAME is the
  name of a Character, and the grant covers every Character on its Account. `false` takes it back. A new
  Realm has no Account until you create one.
- Every new Account can use `.speed` and `.tele`, the Alpha Test Tools. The
  [release notes](./release-notes-0.1.md#what-does-not-work-or-not-yet) say how to turn them off.

A public Realm needs work that LyraCore has not done: checks on movement, limits on what each player
can send, protection against denial of service, and a build without debug commands.
[Operate a native Realm](./native-operations.md) has the deployment steps for a private Realm.
[`SECURITY.md`](../SECURITY.md) says how to report a weakness.
