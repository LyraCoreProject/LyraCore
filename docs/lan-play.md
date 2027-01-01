# Playing from another machine

By default, a Realm listens on `127.0.0.1` only, so a client on another machine cannot reach it. To
let other machines connect, start the Realm with `--lan` and one of its machine's private addresses.
The logon and world listeners then bind to that address.

Use `--lan` only on a network you trust. It is not a way to host a server. See [Security](#security).

**Friends in other houses:** LyraCore does not support play over the internet. Do not forward ports on
your router to let them in. A private network (VPN) between friends is the safer way. See
[Play over a VPN](#play-over-a-vpn).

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

## Play over a VPN

A VPN such as Tailscale connects machines in different houses. It also encrypts chat and mail on the
way, which the client does not do. We tested `--vpn` with a login over Tailscale between two Linux
machines, with our test client. We have not tested other VPNs, or a longer session.

**Everybody in the VPN can reach the Realm.** Invite only people you trust, or limit who can reach
ports `3724` and `8085` in the VPN's own settings. [Security](#security) applies to a VPN too.

1. Connect the VPN on the Realm's machine and on every client machine.
2. Find the VPN address of the Realm's machine. With Tailscale, run `tailscale ip -4`.
3. Stop the Realm, then start it on that address. The option depends on the address:

   | VPN address | Option |
   | --- | --- |
   | `100.64.0.0` to `100.127.255.255`, as in Tailscale | `--vpn` |
   | A [private address](#what---lan-changes) | `--lan` |

   ```bash
   lyracore stop
   lyracore start --vpn 100.101.102.103
   ```

   In a Source Checkout, use `lyracore dev down` and `lyracore dev up --vpn 100.101.102.103`.
4. Set `realmlist.wtf` on every client machine to the same address.

`--vpn` needs 0.1.2 or later. A Realm listens on one address, so with a VPN address every player must be
in the VPN, also a player in your own house.

Some internet providers use the `100.64.0.0/10` range between your router and the internet. Use
`--vpn` only with the address that your VPN gave this machine. The command cannot tell the two apart.

### Start the service after the VPN

At boot, the [systemd service](./quickstart-release.md#keep-the-realm-running) can start before the
VPN has its address. The start then fails, and after five failures in an hour systemd stops trying.
A user service cannot name a system service such as `tailscaled` in `After=`, so let it wait for the
address:

1. In the `[Service]` section, add the `ExecStartPre` line and put the option on the `ExecStart` line:

   ```ini
   ExecStartPre=/bin/sh -c 'until ip -4 addr show | grep -qwF "inet 100.101.102.103"; do sleep 1; done'
   ExecStart=%h/.local/bin/lyracore start --foreground --vpn 100.101.102.103
   ```

2. Run `systemctl --user daemon-reload`, then `systemctl --user restart lyracore`.

`TimeoutStartSec` in that service limits the wait to 30 minutes.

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

This includes a client on the Realm's own machine: with `--lan` or `--vpn`, the game ports do not answer on
`127.0.0.1`.

## What `--lan` changes

`--lan` does two things, and `--vpn` does the same:

1. It binds the logon port (`3724`) and the world port (`8085`) to the address.
2. It makes the realm list advertise that address. Without this, a client on another machine would log
   in and then be told to open its world connection to its own `127.0.0.1`.

Requirements and limits:

- **Private addresses only.** `--lan` accepts addresses in `10.0.0.0/8`, `172.16.0.0/12` and
  `192.168.0.0/16`, and `--vpn` accepts only `100.64.0.0/10`. Both refuse a public address and
  `0.0.0.0`:

  ```text
  lyracore: --lan refuses 0.0.0.0: it is not a private-LAN address. ...
  ```

  The check looks only at the address. A rented server can have a private address and still be
  reachable from the internet, and so can a machine behind a router that forwards ports. Do not use
  `--lan` on either.
- **An address of this machine.** If the machine does not have the address, the command says so
  and does not start the Realm. If it is a VPN address, connect the VPN first.
- **Open ports.** Ports `3724` and `8085` must be open between the two machines.
- **The HTTP endpoint does not move.** It stays on `127.0.0.1` in every mode, on port 3000 unless you
  chose another port with `lyracore init --http-port`.
- **WSL2.** `--lan` needs mirrored networking, so that Ubuntu has the PC's own LAN address. The
  [Windows guide](./windows.md#the-client-says-unable-to-connect) shows the setting. A VPN address must
  also exist inside Ubuntu: run the VPN in Ubuntu, or use mirrored networking. Check it with `ip addr` in
  Ubuntu. We have not tested any of this.

## Battlegrounds with a small group

A match starts only when each side has a minimum number of players in the queue. The import takes
these numbers from vMaNGOS:

| Battleground | `kind` | Minimum per side | Maximum per side | Levels |
| --- | --- | --- | --- | --- |
| Alterac Valley | 1 | 20 | 40 | 51 to 60 |
| Warsong Gulch | 2 | 4 | 10 | 10 to 60 |
| Arathi Basin | 3 | 6 | 15 | 20 to 60 |

To start a match with fewer players, lower the minimum. This command sets Warsong Gulch to one
player per side. For another battleground, use its `kind`. Run it in the project folder, or with
`./lyracore` in a Source Checkout:

```bash
lyracore sql "UPDATE game_battleground_template SET min_players_per_team = 1 WHERE kind = 2"
```

The Realm needs no restart. The queue looks for a match when a player joins or leaves it. If enough
players already wait, one of them must leave the queue and join it again. The next `lyracore import`
sets the minimum back, so run the command again after it.

The same number also controls the early end of a running match. In Warsong Gulch and Arathi Basin,
if a side stays below the minimum for five minutes, the match ends.

These rules still apply:

- **Both factions.** At least one Alliance and one Horde Character must join the queue.
- **Same level range.** Players in different ranges never meet. The ranges hold ten levels, counted
  from the lowest level of the battleground: 10 to 19 and 20 to 29 in Warsong Gulch, for example. In
  Warsong Gulch and Arathi Basin, level 60 is a range of its own. Alterac Valley has one range. A
  player with GM commands can set a level with [`.level`](./commands.md#gm-level-1-and-above).
- **Close sides.** If one side has many more players, some of them wait. If a Group makes its side
  larger than the other by three or more players, no match starts.
- **Deserter.** A player who leaves a match before it ends gets the Deserter debuff and cannot join
  a queue while it lasts.
- **Full world.** Use the default `full-world` import. `alliance-single` does not include the
  battleground maps.

## Security

A LAN Realm is for people you trust. Never expose ports 3000, 3724 or 8085 to the internet, and never
port-forward them. If you chose another HTTP port, the same applies to it.

The World Editor opens one more port, 34180, while you host a
[shared session](./world-editor.md#shared-sessions). The same rule applies to it.

### HTTP port (3000 by default)

The HTTP port is for the Operator. Game clients never use it.

- It listens on `127.0.0.1` only, even with `--lan` or `--vpn`.
- It refuses a request that the browser marks as coming from a web page on another site.
- It refuses a request that is not addressed to `localhost`, a loopback address or the address it
  listens on.
- It refuses every program and user on the same machine that does not send the Operator's token. Without
  the token it answers only a health check (`/v1/ping`), the name and identity of the Realm's database,
  a browser's question about which requests a page may send, and a call from one Shard to another, which
  must carry a token that this Host signed.
- Debug commands are still compiled into every Release. They can change Characters and the world, and
  each one requires the Operator's identity.
- A Package that contains Rust can add commands of its own. Core does not check those commands, so read
  them before you run a Source Checkout, or build a Custom Release, with such a Package.

### Operator credentials

The Operator's credentials are in `.lyracore`, in the project folder. `.lyracore` also holds the
Realm's data. Do not share it or put it where others can read it.

The CLI creates `.lyracore` so that only your user can open it, and `lyracore start` corrects the
permissions of an older folder. If it cannot, it prints a warning and starts anyway.

Keep backups of `.lyracore` private too. They hold the Operator's token, the signing keys, and the
data that protects every player's password. LyraCore has no command that replaces a token. If someone
else may have a copy, keep the HTTP port on `127.0.0.1`, let nobody else use the machine, and start
a new Realm when you can. Tell your players to choose new passwords.

### Logon and world ports (3724 and 8085)

These ports are for players.

- **There is no TLS.** The logon exchange is the client's original SRP6 from 2004. After logon, only
  the packet headers are encrypted, so others on the network can read chat and mail.
- **Logons are limited.** The Logon Limiter allows:
  - three attempts per connection
  - ten failed logons per address each minute
  - eight open logon connections per address, also from `127.0.0.1`

  The Realm also slows down a logon connection that sends more than 30 messages at once, and then
  more than two a second.
- **Session keys expire.** The Session key stored at logon expires after one hour and then refuses new
  world handshakes. World Sessions that are already open continue.
- **Requests are limited.** The Realm slows down an Account that sends far more than the original
  client does. It never disconnects an Account for this. Each Account has three limits:

  | Limit | At once | Then |
  | --- | --- | --- |
  | Requests, such as a search or a cast | 3,000 | 200 a second |
  | Movement messages | 400 | 200 a second |
  | Time that the Realm works on its requests | 2 seconds | a quarter of each second |

  Normal play, also with addons, stays far below them. An addon that looks up more than 3,000 Items at
  once reaches the first one. The player then sees a delay in everything that they do, until the
  Realm has caught up. The other players do not.
- **Connections are limited.** One address can hold 100 connections to the world port. It can open 100
  at once, and then five a second. The logon port has the same limit, but the Logon Limiter closes
  a connection above its eight. Players behind one router or VPN address share all limits for an
  address: 100 can play, and eight can log on at the same moment. The limit of 100 does not count
  connections from the Realm's own machine through `127.0.0.1`.
- **The log names who reached one of these limits.** `lyracore logs` shows the Account for a request
  limit and the address for the limit of 100 connections, at most once a minute for each limit. Limits
  on logons write no such line.
- **Several clients together can still slow the Realm.** So can several devices on the network
  without an Account.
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
  notes](./release-notes-0.2.md#what-does-not-work-or-not-yet) say how, and how to take the tools
  from Accounts that exist.

To remove a player,
[ban the Account or end its Session](./native-operations.md#ban-an-account-or-end-its-session).

### Public Realms

A public Realm needs work that LyraCore has not done:

- checks on movement
- protection against many clients that flood it together
- a build without debug commands

For the deployment steps for a private Realm, see [Operate a native Realm](./native-operations.md). To
report a weakness, follow [`SECURITY.md`](../SECURITY.md).
