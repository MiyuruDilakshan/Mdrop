# Stages 2 to 4: AirDrop link and transfer

**Goal:** send a file from this PC to an iPhone, and receive one back, over AirDrop.

**Spec:** [Mdrop design](../specs/2027-01-01-mdrop-design.md)

The owner asked for all stages to be built with testing at the end. Code that
needs no radio is written and tested first. The radio is then tried in small
steps, because nothing later can work if the card cannot do what AWDL needs.

## Global constraints

- Sources: OpenBSD `iwx` (ISC/BSD), Linux files offered under BSD, the papers
  below, and our own captures. No GPL code.
- Everything received over the air is untrusted: parsers never panic and never
  read past the input.
- Nothing touches the Wi-Fi driver until the restore script exists, has been
  tried, and the owner has said yes.
- Each radio test has a time limit and gives the card back by itself.

## Sources for the protocol

- Stute, Kreitschmann, Hollick: *One Billion Apples' Secret Sauce* (MobiCom 2018),
  figures 4 to 8 and equations 1 and 2.
- Stute et al.: *A Billion Open Interfaces for Eve and Mallory* (USENIX Security
  2019), sections 3 and 4.

The papers do not give the layout of every field (election parameters, data path
state, version). Those are marked `Unconfirmed` in the code until a capture from
a real iPhone agrees with them.

## Tasks

1. **`mdrop-awdl`: frames and timing.** Action frames, sync parameters, channel
   sequence, data frames, link-local addresses, window clock, master election.
   *Done when:* built frames parse back, truncated input never panics, and the
   clock follows equation 1 across sequence wrap.
2. **`mdrop-airdrop`: transfer.** TLS with a self-signed certificate, `/Discover`,
   `/Ask`, `/Upload`, archive reading and writing, safe file names.
   *Done when:* two programs on this PC exchange files and folders, and hostile
   names cannot leave the save folder.
3. **Bluetooth.** Hear an iPhone that wants to share, and send the wake signal.
   *Done when:* the iPhone starts AWDL after our signal (seen in task 6).
4. **Restore script and driver.** A small UMDF driver that maps the card's
   registers, gives out DMA memory and reports interrupts.
   *Done when:* the card is taken and returned, and normal Wi-Fi works again.
5. **`mdrop-iwx`: radio.** Start the firmware, tune, receive everything, inject.
   *Done when:* ordinary beacons are received on channels 6, 44 and 149.
6. **Go or no-go.** Receive the iPhone's AWDL frames, then have it adopt us as a peer.
7. **Link and app.** IPv6 over AWDL, mDNS, then connect Home and Transfers.
   *Done when:* a photo goes each way between this PC and the owner's iPhone, and
   its SHA-256 matches where the phone allows checking.

## Review focus

- Wi-Fi comes back after a crash, a kill, or sleep in the middle of a test.
- Malformed frames and archives from a stranger nearby.
- Two iPhones in range at once.
- Disk full or save folder missing during a transfer.
- A transfer cancelled from either side.
