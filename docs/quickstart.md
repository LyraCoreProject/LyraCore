# Quickstart

LyraCore is a server for World of Warcraft 1.12.1. To use it, you need your own 1.12.1 client,
build 5875. LyraCore does not ship a game client or any game data.

This project is not affiliated with, endorsed by or sponsored by Blizzard Entertainment, Inc.
*World of Warcraft* is a trademark of Blizzard Entertainment, Inc.

## I want to run LyraCore

Download the Official Release. You can still change the server without touching the source by using
Packages. A Package can add or change spells and add scripts. It cannot add or change quests, items or
creatures. To move spawns and edit items, creatures and spells, use the
[World Editor](./world-editor.md), which the Release contains. Live reload of Rust code is not part
of the Release. It needs the source.

→ [Run the Official Release](./quickstart-release.md)

## I want to change core systems

Clone the source and make your changes. With [`lyracore dev watch`](./development-reload.md), most
Rust changes go into the running Realm when you save, while you stay logged in. A change that the
Realm cannot load this way, such as a removed table, needs a restart, which logs players out.

Then [build a Release](./releasing.md#build-one) to run on a server or share. For a checkout of 0.2.0,
run `lyracore build --version 0.2.0+myname`.

A Release runs on the operating system and processor type it was built on. On Linux, it also needs
the same glibc version as the build machine, or a newer one.

→ [Build from source](./quickstart-source.md)
