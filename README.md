# BotCord

A fast desktop client for Discord **bot** accounts. Log in with a bot token and use the bot like a normal Discord account: browse its servers, read channels and send messages.

BotCord only accepts bot tokens. User tokens are not supported and never will be.

> This is the Rust rewrite. The old Electron version lives on the `legacy/main` branch.

## Status

Early work in progress. The goal for the first version is servers, channels, reading and sending plain text messages, and a basic member list. Embeds, attachments, DMs, threads, voice and the rest come after that.

## Building

BotCord is written in Rust with [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) (through [GPUI Kit](https://github.com/longbridge/gpui-kit)) and [twilight](https://github.com/twilight-rs/twilight). You need the latest stable Rust.

On Debian or Ubuntu, install the system libraries first:

```bash
sudo apt install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libx11-xcb-dev libfontconfig-dev
```

Then build and run:

```bash
cargo run --release
```

## Layout

- `crates/botcord-core`: everything that talks to Discord, with no UI code.
- `crates/botcord-app`: the GPUI desktop app (the `botcord` binary).
- `packaging/`: desktop entry and other packaging files.

## License

All rights reserved. See [LICENSE](LICENSE).
