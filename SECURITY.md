# Security

LyraCore 0.1 is an early release. It is made for one machine, or a home network of people you trust. It is
not made for a public Realm.

## What 0.1 supports

| Use | Supported |
| --- | --- |
| A Realm and a client on your own machine | Yes |
| Players on a private LAN whom you trust, with `--lan` | Yes |
| Players in a private VPN whom you trust, with `--lan` or `--vpn` | Yes, but not tested |
| A Realm on a machine whose other users you do not trust | No |
| A public Realm, a VPS, or any port open to the internet | No |

A public Realm is not safe for three reasons:

- The Module trusts the client's movement, so a modified client can cheat.
- Several players or devices together can slow the Realm for everyone. The Realm limits what
  [each Account and each address](./docs/lan-play.md#logon-and-world-ports-3724-and-8085) can ask of it.
- Traffic is not encrypted beyond the client's own packet headers. Others on the network can read
  chat and mail.

The HTTP port listens on your own machine and answers only the Operator. Other programs and users on that
machine cannot read Characters, mail or chat through it, and cannot change the Realm. We still do not
support a machine whose other users you do not trust:

- They can connect to the game ports, and they can slow the Realm and the whole machine.
- Whoever can read the files in `.lyracore`, such as an administrator, has the Operator's token and
  controls the Realm.
- While the Realm is stopped, they can put a program of their own on its ports.

[Security on a LAN](./docs/lan-play.md#security) says what each port does and refuses.

Fixes go into the next release. We do not patch older ones.

A Package's Rust code runs inside the Module, and its Datascripts run on your machine. Install only
Packages whose author you trust.

The Host runs the Module as WebAssembly with Wasmtime 39. LyraCore 0.1 does not treat a Module as
untrusted code. Publish only a Module that you built from source you trust. Only the Operator can
publish one.

## Report a vulnerability

Send a private message to a maintainer on the [LyraCore Discord](https://discord.gg/Gakp3XF3D4).
Do not post it in a channel, an issue or a pull request. Say which Release or commit you run, what someone
can do, and how you found it. LyraCore is maintained by a few people in their spare time, so an
answer can take a while.

## What counts

We treat these as vulnerabilities, in an early release too:

- a web page, or a player on the LAN, can change another player's Character, Items, money or mail;
- a player gets GM commands or other Operator rights without a grant;
- someone who is not the Operator can change the Realm, or read Characters, mail or chat, through the
  HTTP port;
- someone can log on to an Account without its password, or read its verifier or Session key;
- a player or a stranger can stop the Realm or damage its data with a few messages, rather than with
  a flood of traffic;
- a player can crash the Realm, or duplicate Items or money, with steps that work again and again;
- a client, a web page or an imported file can run code on the Operator's machine.

We know about these, and they are documented. Do not report them as vulnerabilities:

- movement cheats with a modified client;
- a player or a stranger who slows or fills a Realm with traffic;
- chat and mail that can be read on the network;
- `.speed` and `.tele`, which every new Account has in 0.1;
- anything that needs the Operator's own files or credentials.

If you are not sure, report it privately.
