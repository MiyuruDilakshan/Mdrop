use mdrop_airdrop::message::Ask;
use mdrop_airdrop::tls::Identity;
use mdrop_airdrop::{client, server};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

fn identity() -> &'static Identity {
    static IDENTITY: OnceLock<Identity> = OnceLock::new();
    IDENTITY.get_or_init(|| Identity::generate().unwrap())
}

struct Phone {
    save_dir: PathBuf,
    accept: bool,
    asked: Mutex<Vec<Ask>>,
}

impl server::Receiver for Phone {
    fn name(&self) -> String {
        "Test phone".into()
    }
    fn ask(&self, ask: &Ask) -> bool {
        self.asked.lock().unwrap().push(ask.clone());
        self.accept
    }
    fn save_dir(&self) -> PathBuf {
        self.save_dir.clone()
    }
    fn progress(&self, _bytes: u64) -> bool {
        true
    }
    fn finished(&self, _result: &std::io::Result<Vec<PathBuf>>) {}
}

fn start(save_dir: &Path, accept: bool) -> (Arc<Phone>, impl Fn() -> TcpStream) {
    let phone = Arc::new(Phone { save_dir: save_dir.into(), accept, asked: Mutex::default() });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let receiver = phone.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let receiver = receiver.clone();
            thread::spawn(move || {
                let _ = server::serve(identity().accept(stream.unwrap()).unwrap(), &*receiver);
            });
        }
    });
    (phone, move || TcpStream::connect(address).unwrap())
}

#[test]
fn sends_files_to_a_receiver_that_accepts() {
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let photo = from.path().join("photo.jpg");
    let data: Vec<u8> = (0..3_000_000u32).map(|i| ((i * 31) >> 3) as u8).collect();
    fs::write(&photo, &data).unwrap();
    let (phone, connect) = start(to.path(), true);

    let found = client::discover(identity().connect(connect()).unwrap()).unwrap();
    assert_eq!(found.as_deref(), Some("Test phone"));

    let mut last = 0;
    let sent = client::send(identity().connect(connect()).unwrap(), "My PC", &[photo], &mut |n| {
        last = n;
        true
    })
    .unwrap();
    assert_eq!(sent, client::Outcome::Sent);
    assert_eq!(last, data.len() as u64);
    assert_eq!(fs::read(to.path().join("photo.jpg")).unwrap(), data);
    let asked = phone.asked.lock().unwrap();
    assert_eq!(asked[0].sender_computer_name, "My PC");
    assert_eq!(asked[0].files[0].file_name, "photo.jpg");
    assert_eq!(asked[0].files[0].file_type, "public.jpeg");
}

#[test]
fn declined_means_nothing_is_saved() {
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let file = from.path().join("a.txt");
    fs::write(&file, "x").unwrap();
    let (_, connect) = start(to.path(), false);
    let sent = client::send(identity().connect(connect()).unwrap(), "PC", &[file], &mut |_| true);
    assert_eq!(sent.unwrap(), client::Outcome::Declined);
    assert_eq!(fs::read_dir(to.path()).unwrap().count(), 0);
}

#[test]
fn upload_without_asking_is_refused() {
    let to = tempfile::tempdir().unwrap();
    let (_, connect) = start(to.path(), true);
    let mut stream = identity().connect(connect()).unwrap();
    stream.write_all(b"POST /Upload HTTP/1.1\r\nContent-Length: 3\r\n\r\nabc").unwrap();
    let mut reply = [0; 12];
    stream.read_exact(&mut reply).unwrap();
    assert_eq!(&reply, b"HTTP/1.1 403");
    assert_eq!(fs::read_dir(to.path()).unwrap().count(), 0);
}

#[test]
fn nonsense_requests_do_not_hang_or_panic() {
    let to = tempfile::tempdir().unwrap();
    let (_, connect) = start(to.path(), true);
    let long = format!("POST /{} HTTP/1.1\r\n\r\n", "a".repeat(100_000));
    for request in [
        "\r\n\r\n",
        "POST /Ask HTTP/1.1\r\nContent-Length: 99999999999999\r\n\r\n",
        "POST /Ask HTTP/1.1\r\nContent-Length: 3\r\n\r\nabc",
        "POST /Ask HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n",
        &long,
    ] {
        let mut stream = identity().connect(connect()).unwrap();
        let _ = stream.write_all(request.as_bytes());
        let _ = stream.sock.shutdown(std::net::Shutdown::Write);
        let mut reply = Vec::new();
        let _ = stream.read_to_end(&mut reply);
        assert!(reply.is_empty() || reply.starts_with(b"HTTP/1.1 4"), "{reply:?}");
    }
}
