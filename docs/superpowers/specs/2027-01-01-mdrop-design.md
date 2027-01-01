# Mdrop design

## Intent

A Windows PC should show up in an iPhone's AirDrop sheet and be able to send to
iPhones the same way, with no app on the phone and no shared Wi-Fi network.
Mdrop stays in the tray and is always ready.

## Goals

1. Send and receive files and folders with Apple devices over AirDrop.
2. Work without a shared network or internet connection.
3. Right-click any selection of files and folders in Explorer, choose
   **Share with Mdrop**, pick a device, and send.
4. Home, Transfers and Settings pages, with light, dark and system themes.
5. Closing the window keeps Mdrop in the tray. Only **Quit** ends it.
6. High speed. Target: 20 MB/s or more on an Intel AX201. This is a target to
   measure, not a promise.
7. Our own code, MIT licensed.

## Not in version 1

- "Contacts Only" AirDrop, which needs an Apple ID certificate. The phone must be
  set to **Everyone** (called **Everyone for 10 Minutes** on newer iOS).
- Wi-Fi cards other than the Intel AX201 (PCI `8086:A0F0`).
- Android. It uses a different protocol (Quick Share) and gets its own stage.

## What would make this a failure

- The PC is left without working Wi-Fi.
- Files are accepted without the user agreeing, unless they turned that on.
- The app says AirDrop is on when the radio is not working.

## Constraints

- AirDrop's data link is AWDL. It needs monitor-style receive, frame injection
  and tight timing. Intel's Windows driver offers none of these, so Mdrop must
  control the card itself while AirDrop is in use.
- Windows loads a driver only if it is signed by a certificate the PC trusts.
  Without a paid certificate, setup creates one on the PC, adds it to Trusted
  Root and Trusted Publishers, and deletes its private key. Setup explains this
  and asks first.
- While Mdrop holds the card, normal Wi-Fi is off. Version 1 takes the card only
  when AirDrop is turned on or a share starts, and returns it afterwards.
  Staying online during AirDrop is a later improvement.

## Licence rules

Allowed as source material, with their notices kept in `THIRD_PARTY_NOTICES.md`:

- OpenBSD `if_iwx.c`, `if_iwxreg.h`, `if_iwxvar.h` (ISC, and dual BSD/GPL for
  which we choose BSD). Covers this card family and includes monitor mode.
- Linux `iwlwifi` files marked `GPL-2.0 OR BSD-3-Clause`, under BSD-3-Clause.
- Published AWDL and AirDrop research papers, and our own packet captures.

Not allowed: code from OWL, OpenDrop, nekodrop or any other GPL project.
The owner later asked us to learn from how nekodrop does this. We read its
documentation for the approach and for facts about the hardware, and write our own
code from the sources above. No nekodrop code is copied or translated.

What its documentation taught us:

- A small UMDF driver that only passes register access through is enough. No kernel
  driver, test signing or Secure Boot change is needed.
- DMA memory can come from locked physical pages (Windows' AWE functions), which
  needs a right that only a service running as SYSTEM should have.
- Receive works by polling memory; interrupts are not required.
- The card must be told to stop DMA before those pages are freed, also after a crash.
- An AX201 reached over 40 MB/s with this design, so our speed target is realistic.

Intel firmware is not stored in this repository. Setup downloads it, checks its
SHA-256, and keeps Intel's licence beside it.

## Approaches considered

| Approach | Trade-off |
|---|---|
| Build on nekodrop | Fastest, but forces GPL-2.0. Rejected by the owner. |
| **Our own stack (chosen by the owner)** | Keeps MIT and full control. The radio is hard and may not work on the first design. |
| ESP32 USB radio | Simple radio, but extra hardware and very slow. |
| Same-network web sharing | Easy, but not AirDrop and needs a shared network. |

## Parts

```text
Explorer menu (mdrop_shell.dll) --share list--> Mdrop app (user)
                                                |  named pipe
                                                v
                                         Mdrop service (SYSTEM)
                                                |
                                  AWDL + Intel radio code (user mode)
                                                |
                                    small register-access driver
                                                |
                                          AX201 Wi-Fi card
```

| Part | Job | Language |
|---|---|---|
| `crates/mdrop-core` | Settings, history, share lists, shared types | Rust |
| `app` | Window, tray, notifications (Tauri 2, plain HTML/CSS/JS) | Rust + web UI |
| `crates/mdrop-shell` | Explorer menu entry | Rust |
| `crates/mdrop-airdrop` | Bluetooth wake-up, mDNS, HTTPS, archives, send/receive | Rust |
| `crates/mdrop-awdl` | AWDL frames, timing, election, peers | Rust |
| `crates/mdrop-iwx` | AX201 firmware, queues, receive, transmit | Rust |
| `crates/mdrop-service` | Takes and returns the card, recovers after crashes | Rust |
| `driver` | Passes register access to the service, and stops the card if the service dies | C, UMDF 2 |

Tauri is used because it is MIT/Apache licensed, has tray, autostart and single
instance support, and uses the WebView2 runtime already in Windows 11.

## What the user sees

**Home.** A large AirDrop on/off switch with its real state: not set up, off,
starting, on, or error with a reason. Below it, nearby devices. Files can be
chosen with a button or dropped on the window, then a device is clicked.

**Transfers.** Active transfers show file name, progress, speed, time left and
Cancel. History lists past transfers with **Open** and **Show in folder**.

**Settings.** PC name, save folder (default `Downloads\Mdrop`), ask before
receiving (on), start with Windows (on), notifications (on), theme (system).

**Tray.** Left-click opens the window. Right-click: Open, AirDrop on/off, Quit.

**Explorer.** **Share with Mdrop** appears for files, folders and mixed
multi-selections. It opens Mdrop with the selection loaded and starts looking for
devices. On Windows 11 it should be in the first menu. That requires a signed
package, so until setup installs one it appears under **Show more options**.

**Receiving.** A notification names the sender, file count and size, with
Accept and Decline. No answer counts as Decline.

## Rules

- A received name can never escape the save folder. Reserved Windows names and
  characters are replaced. Existing files are never overwritten: `a (2).jpg`.
- Partial files use a temporary name and are removed on failure or cancel.
- Free disk space is checked before accepting.
- Before the card is first taken, a standalone restore script is installed that
  works even if Mdrop is broken. The service returns the card if it crashes, and
  on shutdown, Quit and uninstall.
- No analytics and no cloud. The only download is Intel's firmware during setup.

## Supported Apple devices

The aim is every iPhone, iPad and Mac with AirDrop. Upload formats changed over
the years, so old and new formats both need support. We claim a version as
supported only after testing it on a real device.

## Stages

Each stage gets its own plan, commits and push.

1. **Desktop app:** tray, pages, themes, settings, file selection, Explorer menu.
   AirDrop honestly shows "not set up".
2. **Radio proof:** restore script, register driver, firmware start, then
   receive an iPhone's AWDL frames and send frames back. **This is the go/no-go
   point.** If it fails, we stop and choose again before spending more effort.
3. **AWDL link:** sync with an iPhone and exchange IPv6 packets.
4. **AirDrop:** discovery, receive and send, first between two programs on one
   PC, then with a real iPhone.
5. **Speed and reliability:** aggregation, 5 GHz, sleep and resume, crashes.
6. **Installer:** driver, service, firmware, first-menu Explorer entry, uninstall.
7. **Android:** Quick Share, including transfer without a shared network if the
   protocol and this card allow it.

Stages 2 to 5 need the owner's iPhone nearby and interrupt the PC's Wi-Fi.

## Left to the builder

Crate versions, internal module layout, visual details, and log format.

## Staying online (added 2027-01-01)

The owner does not want tests to take the PC offline. No test may take the
Wi-Fi card while it is the PC's only connection, unless the owner agrees to
that test.

A Wi-Fi card can have only one driver at a time, and Intel's driver can't speak
AWDL. So AirDrop on the built-in card always means taking it from Windows. That
leaves these ways to stay online:

| Way | Online during AirDrop | Cost |
|---|---|---|
| Second connection (USB tethering, cable or USB Wi-Fi) | Yes | Something to plug in. No extra code. |
| Mdrop also joins the router while it has the card | Yes, except a short break when switching | Large: our own WPA2 and WPA3 code and a virtual network adapter. |
| Take the card only for a transfer | No, for about a minute each time | Smallest. |

nekodrop offers the last two. We studied its documentation, source layout and
comments to learn this. No nekodrop code is copied or translated.

Until then the AirDrop switch only listens over Bluetooth. Later, hearing a
device that wants to share is what makes Mdrop take the card.
