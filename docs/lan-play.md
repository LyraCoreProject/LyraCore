# Playing from another machine

By default, a Realm listens on `127.0.0.1` only, so a client on another machine cannot reach it. To
let other machines connect, start the Realm with `--lan` and one of its machine's private addresses.
The logon and world listeners then bind to that address.

Use `--lan` only on a network you trust. It is not a way to host a server. See [Security](#security).

**Friends in other houses:** 0.1 does not support play over the internet. Do not forward ports on
your router to let them in. A private network (VPN) between friends is the safer way, but we have
not tested one. `--lan` accepts only [private addresses](#what---lan-changes). It refuses the
`100.x.y.z` addresses that some VPNs use, so LyraCore 0.1 cannot listen on such a VPN.

## Start the Realm on a LAN address

The examples use `192.168.1.50`. To find your machine's address, run `ip addr` (Linux) or `ifconfig`
(macOS).

Listener addresses change only on a restart, so stop a running Realm first.

In the project folder of a Release:

```bash
lyracore stop
lyracore start --lan 192.168.1.50
```

In a Source Checkout:

```bash
lyracore dev down
lyracore dev up --lan 192.168.1.50
```

When the Realm is ready, the start command prints the Realm's address and the folder that holds its
data:

```text
Native Realm is ready on 192.168.1.50. State: /home/you/my-realm/.lyracore/native-data
```

Pass `--lan` at every start. A start without it listens on `127.0.0.1` again.

If a [systemd service](./quickstart-release.md#keep-the-realm-running) starts your Realm:

1. Add `--lan 192.168.1.50` to the service's `ExecStart` line.
2. Run `systemctl --user daemon-reload`.
3. Restart the service.

## Create an Account for each player

Players cannot register themselves. The Operator runs this in the project folder, once for each
player:

```bash
lyracore account create NAME
```

The command refuses a name that exists. To set a new password for a player, run
`lyracore account password NAME`.

You set each player's password, so ask them for one that they use nowhere else.

## Configure the clients

On every client machine, set `realmlist.wtf` to:

```text
set realmlist "192.168.1.50"
```

This includes a client on the Realm's own machine: with `--lan`, the game ports do not answer on
`127.0.0.1`.

## What `--lan` changes

`--lan` does two things:

1. It binds the logon port (`3724`) and the world port (`8085`) to the address.
2. It makes the realm list advertise that address. Without this, a client on another machine would log
   in and then be told to open its world connection to its own `127.0.0.1`.

Requirements and limits:

- **Private addresses only.** `--lan` accepts addresses in `10.0.0.0/8`, `172.16.0.0/12` and
  `192.168.0.0/16`. It refuses a public address or `0.0.0.0`:

  ```text
  lyracore: --lan refuses 0.0.0.0: it is not a private-LAN address. ...
  ```

  The check looks only at the address. A rented server can have a private address and still be
  reachable from the internet, and so can a machine behind a router that forwards ports. Do not use
  `--lan` on either.
- **Open ports.** Ports `3724` and `8085` must be open between the two machines.
- **The HTTP endpoint does not move.** It stays on `127.0.0.1` in every mode, on port 3000 unless you
  chose another port with `lyracore init --http-port`.
- **WSL2.** `--lan` needs mirrored networking, so that Ubuntu has the PC's own LAN address. The
  [Windows guide](./windows.md#the-client-says-unable-to-connect) shows the setting. We have not
  tested this.

## Security

A LAN Realm is for people you trust. Never expose ports 3000, 3724 or 8085 to the internet, and never
port-forward them. If you chose another HTTP port, the same applies to it.

The World Editor opens one more port, 34180, while you host a
[shared session](./world-editor.md#shared-sessions). The same rule applies to it.

### HTTP port (3000 by default)

The HTTP port is for the Operator. Game clients never use it.

- It listens on `127.0.0.1` only, even with `--lan`.
- It refuses a request that the browser marks as coming from a web page on another site.
- It refuses a request that is not addressed to `localhost`, a loopback address or the address it
  listens on.
- Browsers do not mark a plain `GET`, such as a request for an image. The port answers such a request,
  but the web page cannot read the answer.
- Only the Operator can create a database through it.
- Debug commands are still compiled into every 0.1 Release. They can change Characters and the world, and
  each one requires the Operator's identity.
- A Package that contains Rust can add commands of its own. Core does not check those commands, so read
  them before you run a Source Checkout, or build a Custom Release, with such a Package.
- Other programs and users on the same machine can still connect to the port. They can read
  Characters, mail and nearby chat without a password. Run the Realm on a machine whose users you
  trust.

### Operator credentials

The Operator's credentials are in `.lyracore`, in the project folder. `.lyracore` also holds the
Realm's data. Do not share it or put it where others can read it.

The CLI creates `.lyracore` so that only your user can open it, and `lyracore start` corrects the
permissions of an older folder. If it cannot, it prints a warning and starts anyway.

Keep backups of `.lyracore` private too. They hold the Operator's token, the signing keys, and the
data that protects every player's password. 0.1 has no command that replaces a token. If someone
else may have a copy, keep the HTTP port on `127.0.0.1`, let nobody else use the machine, and start
a new Realm when you can. Tell your players to choose new passwords.

### Logon and world ports (3724 and 8085)

These ports are for players.

- **There is no TLS.** The logon exchange is the client's original SRP6 from 2004. After logon, only
  the packet headers are encrypted, so others on the network can read chat and mail.
- **Logons are limited.** The Logon Limiter allows:
  - three attempts per connection
  - ten failed logons per address each minute
  - eight open logon connections per address
- **Session keys expire.** The Session key stored at logon expires after one hour and then refuses new
  world handshakes. World Sessions that are already open continue.
- **Most requests are not limited.** Only logons and chat are. One player, or a device on the
  network without an Account, can slow the Realm or keep others from connecting.
- **Movement is trusted.** The Module does not refuse or correct movement that looks impossible. It
  notes such movement in a table for about a second and keeps no log. A modified client can cheat.

### Account rights

A new Realm has no Account until you create one. A new Account has these rights:

- **No GM commands.** You grant them with `lyracore character gm NAME true`, where `NAME` is the
  name of a Character. The grant covers every Character on that Character's Account. It gives GM
  level 3: the player can create Items and money, set levels, become invulnerable and change the XP
  rate for the whole Realm. Grant it only to someone you would trust with every Character. It does
  not give access to the Operator's credentials. Use `false` to take it back.
- **Alpha Test Tools.** A new Account can use `.speed` and `.tele` unless you turn that off for new
  Accounts first. Do it before you create Accounts for other people. The [release
  notes](./release-notes-0.1.md#what-does-not-work-or-not-yet) say how, and how to take the tools
  from Accounts that exist.

To remove a player,
[ban the Account or end its Session](./native-operations.md#ban-an-account-or-end-its-session).

### Public Realms

A public Realm needs work that LyraCore has not done:

- checks on movement
- limits on what each player can send
- protection against denial of service
- a build without debug commands

For the deployment steps for a private Realm, see [Operate a native Realm](./native-operations.md). To
report a weakness, follow [`SECURITY.md`](../SECURITY.md).
