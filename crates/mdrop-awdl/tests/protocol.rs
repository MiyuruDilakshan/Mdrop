use mdrop_awdl::clock::Clock;
use mdrop_awdl::data::{link_local, DataFrame};
use mdrop_awdl::election::Election;
use mdrop_awdl::frame::{ActionFrame, ChannelSequence, Subtype, SyncParams, Tlv};
use mdrop_awdl::Mac;

const IPHONE: Mac = [0x92, 0xb6, 0x07, 0xcc, 0x00, 0x46];
const PC: Mac = [0x02, 1, 2, 3, 4, 5];

fn sync() -> SyncParams {
    SyncParams {
        tx_channel: 44,
        tx_counter: 40,
        master_channel: 44,
        af_period: 110,
        flags: 0x1800,
        remaining_aw: 8,
        master: IPHONE,
        sequence: 0x1234,
        beacon_alignment: 0,
        channels: ChannelSequence::social(44, 6),
    }
}

/// Byte by byte from figures 4, 6 and 8 of the AWDL paper.
#[test]
fn layout_matches_the_paper() {
    let frame = ActionFrame {
        subtype: Subtype::Psf,
        phy_tx_time: 0x0403_0201,
        target_tx_time: 0x0403_0200,
        tlvs: vec![Tlv::Sync(sync())],
    };
    let bytes = frame.to_bytes();
    assert_eq!(bytes[..16], [127, 0, 0x17, 0xf2, 8, 0x10, 0, 0, 1, 2, 3, 4, 0, 2, 3, 4]);
    let body = &bytes[19..];
    assert_eq!(bytes[16], 4);
    assert_eq!(u16::from_le_bytes([bytes[17], bytes[18]]) as usize, body.len());
    assert_eq!(body[..5], [44, 40, 0, 44, 0]);
    assert_eq!(body[5..9], [16, 0, 110, 0]);
    assert_eq!(body[17..21], [3, 3, 3, 3]);
    assert_eq!(body[21..27], IPHONE);
    assert_eq!(body[27..31], [4, 0, 0x34, 0x12]);
    assert_eq!(body[33..39], [15, 0, 0, 3, 0xff, 0xff]);
    assert_eq!(body[39..55], [44, 44, 44, 44, 0, 0, 0, 0, 6, 44, 44, 44, 0, 0, 0, 0]);
}

#[test]
fn frames_survive_a_round_trip() {
    let frame = ActionFrame {
        subtype: Subtype::Mif,
        phy_tx_time: 10,
        target_tx_time: 7,
        tlvs: vec![
            Tlv::Sync(sync()),
            Tlv::Channels(ChannelSequence::social(149, 6)),
            Tlv::SyncTree(vec![IPHONE, PC]),
            Tlv::Other { kind: 200, data: vec![1, 2, 3] },
        ],
    };
    assert_eq!(ActionFrame::parse(&frame.to_bytes()).unwrap(), frame);
}

#[test]
fn damaged_frames_never_panic() {
    let frame = ActionFrame {
        subtype: Subtype::Mif,
        phy_tx_time: 0,
        target_tx_time: 0,
        tlvs: vec![Tlv::Sync(sync()), Tlv::SyncTree(vec![PC])],
    };
    let good = frame.to_bytes();
    for end in 0..good.len() {
        let _ = ActionFrame::parse(&good[..end]);
    }
    for i in 0..good.len() {
        for value in [0, 1, 0x7f, 0xff] {
            let mut bad = good.clone();
            bad[i] = value;
            let _ = ActionFrame::parse(&bad);
        }
    }
    assert!(ActionFrame::parse(&good[..good.len() - 1]).is_none(), "a cut field is refused");
    assert!(ActionFrame::parse(&[127, 0, 0x50, 0xf2, 8, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_none());
}

#[test]
fn clock_follows_equation_one() {
    // tAW * 1024 - (phy - target) + received
    let clock = Clock::from_sync(&sync(), 1_000_300, 1_000_000, 5_000_000);
    let start = 5_000_000 + 40 * 1024 - 300;
    assert_eq!(clock.next_eaw(5_000_000), (start, 0x1234 / 4 * 4 + 4));
    assert_eq!(clock.sequence_at(start), 0x1234 / 4 * 4 + 4);
    assert_eq!(clock.sequence_at(start + 16 * 1024), 0x1234 / 4 * 4 + 5);
    assert_eq!(clock.sequence_at(start - 1), 0x1234 / 4 * 4 + 3);
}

#[test]
fn clock_survives_sequence_wrap() {
    let near_end = SyncParams { sequence: 0xfffc, tx_counter: 0, ..sync() };
    let clock = Clock::from_sync(&near_end, 0, 0, 1_000_000);
    assert_eq!(clock.sequence_at(1_000_000), 0);
    assert_eq!(clock.sequence_at(1_000_000 - 1), 0xffff);
}

#[test]
fn channel_follows_equation_two() {
    let channels = ChannelSequence::social(44, 6);
    assert_eq!(channels.at(0), 44);
    assert_eq!(channels.at(15), 44);
    assert_eq!(channels.at(16), 0);
    assert_eq!(channels.at(32), 6);
    assert_eq!(channels.at(64 + 35), 6);
}

#[test]
fn data_frames_survive_a_round_trip() {
    let bytes = DataFrame { sequence: 0x0102, ethertype: 0x86dd, payload: &[9, 8] }.to_bytes();
    assert_eq!(
        bytes,
        [0xaa, 0xaa, 3, 0, 0x17, 0xf2, 8, 0, 3, 4, 2, 1, 0, 0, 0x86, 0xdd, 9, 8]
    );
    let back = DataFrame::parse(&bytes).unwrap();
    assert_eq!((back.sequence, back.ethertype, back.payload), (0x0102, 0x86dd, &[9u8, 8][..]));
    for end in 0..16 {
        assert!(DataFrame::parse(&bytes[..end]).is_none());
    }
}

/// The example address in the AirDrop paper, figure 2.
#[test]
fn address_comes_from_the_mac() {
    assert_eq!(link_local(IPHONE).to_string(), "fe80::90b6:7ff:fecc:46");
}

#[test]
fn adopts_the_strongest_master_and_avoids_loops() {
    let mut election = Election::new(PC, 60);
    assert_eq!(election.master(0), PC);
    election.heard(IPHONE, IPHONE, 520, &[IPHONE], -50, 0);
    assert_eq!(election.master(0), IPHONE);

    let other = [6; 6];
    election.heard(other, other, 530, &[other, PC], -50, 0);
    assert_eq!(election.master(0), IPHONE, "its path already contains us");
    election.heard(other, other, 530, &[other], -90, 0);
    assert_eq!(election.master(0), IPHONE, "too weak to rely on");

    let timeout = 96 * 16 * 1024;
    assert_eq!(election.master(timeout), IPHONE);
    assert_eq!(election.master(timeout + 1), PC, "the master went silent");
}

/// Sent by an iPhone 8 Plus, with its address replaced. Each has the time it
/// arrived, in microseconds.
const FROM_AN_IPHONE: [(u64, &str); 3] = [
    (0, "7f0017f2081000007e7cb14cf77bb14c044900061000060010006e0000181000100000000303030392b607cc00460400630300000f010003ffff1d971d971d971d971d971d97000000002b061d971d971d971d971d97000000000000051500000000000092b607cc0046080200000802000000001229000f030003ffff9580958095809580958095800000000006519580958095809580958000000000000000060b00000000240000008800400418280092b607cc004692b607cc00463b00000000000000080200000802000000000000000000003b0000000c2f00239f4c4b000700000000000000000092b607cc00460400000000007d1000003b0000009d310000000300009500000007090000006f0117ffff0000110e00bf0c32008003faff0000faff00001502007102"),
    (2471076, "7f0017f2081000003531d74cc930d74c044900062300060010006e0000181000100000000303030392b607cc00460400f90300000f010003ffff1d9700001d97000000000000000000002b061d971d97000000000000000000000000051500000000000092b607cc0046080200000802000000001229000f030003ffff9580000095800000000000000000000006519580958000000000000000000000000000060b00000000240000008800400418280092b607cc004692b607cc00463c00000000000000080200000802000000000000000000003c0000000c2f00239f4c4b000700000000000000000092b607cc00460400000000007d1000003c000000e73d0000c00300009800000007090000006f0117ffff0000110e00bf0c32008003faff0000faff00001502007102"),
    (4837206, "7f0017f208100000f84bfb4cc24bfb4c044900061c00060010006e0000181000100000000303030392b607cc004604008a0400000f010003ffff1d9700001d97000000000000000000002b061d971d97000000000000000000000000051500000000000092b607cc0046080200000802000000001229000f030003ffff9580000095800000000000000000000006519580958000000000000000000000000000060b00000000240000008800400418280092b607cc004692b607cc00463d00000000000000080200000802000000000000000000003d0000000c2f00239f4c4b000700000000000000000092b607cc00460400000000007d1000003d000000304a0000800400009900000007090000006f0117ffff0000110e00bf0c32008003faff0000faff00001502007102"),
];

fn iphone_frames() -> Vec<(u64, ActionFrame)> {
    let bytes = |hex: &str| (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect::<Vec<_>>();
    FROM_AN_IPHONE.iter().map(|(at, hex)| (1_000_000 + at, ActionFrame::parse(&bytes(hex)).unwrap())).collect()
}

#[test]
fn a_real_iphone_is_understood() {
    let (_, frame) = &iphone_frames()[0];
    let sync = frame.sync().unwrap();
    assert_eq!((sync.master, sync.af_period, sync.flags), (IPHONE, 110, 0x1800));
    let channels: Vec<_> = (0..16).map(|slot| sync.channels.at(slot * 4)).collect();
    assert_eq!(channels, [149, 149, 149, 149, 149, 149, 0, 0, 6, 149, 149, 149, 149, 149, 0, 0]);
    let other = frame.tlvs.iter().find_map(|t| if let Tlv::Channels(c) = t { Some(c) } else { None }).unwrap();
    assert_eq!(other.at(0), 149);
    let election = frame.tlvs.iter().find_map(|t| if let Tlv::ElectionV2(e) = t { Some(e) } else { None }).unwrap();
    assert_eq!((election.master, election.sync_to, election.distance), (IPHONE, IPHONE, 0));
    assert_eq!((election.master_metric, election.self_metric), (520, 520));
}

#[test]
fn an_iphones_clock_is_predictable() {
    let frames = iphone_frames();
    let clock = |(at, frame): &(u64, ActionFrame)| {
        Clock::from_sync(frame.sync().unwrap(), frame.phy_tx_time, frame.target_tx_time, *at)
    };
    let first = clock(&frames[0]);
    for later in &frames[1..] {
        let ((a, number_a), (b, number_b)) = (first.next_eaw(later.0), clock(later).next_eaw(later.0));
        assert_eq!(number_a, number_b);
        assert!(a.abs_diff(b) < 2000, "{} us apart", a.abs_diff(b));
    }
}
