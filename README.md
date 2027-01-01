# Mdrop

AirDrop for Windows, written in Rust. The goal is to share files between a
Windows PC and nearby iPhones, iPads and Macs without joining the same Wi-Fi
network.

**Status: stage 1 of 7. Mdrop can't send or receive files yet.** The desktop app
works, and the AirDrop radio comes next.

What works now:

- Window with Home, Transfers and Settings, in light and dark themes
- Runs in the tray after the window is closed, and can start with Windows
- Collects files from a file picker, drag and drop, or **Share with Mdrop** in
  File Explorer

## Build

You need Windows 11, [Rust](https://rustup.rs), and Visual Studio Build Tools
with the C++ tools and a Windows SDK.

```powershell
cargo build --release
```

```powershell
.\target\release\mdrop.exe
```

To add **Share with Mdrop** to File Explorer for your user account:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\dev-register-shell.ps1 -Build release
```

On Windows 11 it is under **Show more options**. Add `-Remove` to take it out.

## Test

```powershell
cargo test --workspace
```

```powershell
cargo clippy --workspace --all-targets -- -D warnings
```

## More

- [Design and stages](docs/superpowers/specs/2027-01-01-mdrop-design.md)
- [Third-party notices](THIRD_PARTY_NOTICES.md)

Mdrop is not affiliated with Apple. AirDrop is a trademark of Apple Inc.

## License

MIT. See [LICENSE](LICENSE).
