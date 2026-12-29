//! A made-up phone on this computer's loopback, speaking phyphox's documented interface.

use super::*;
use std::net::TcpListener;

const CONFIG: &str = r#"{"title":"Acceleration with g","inputs":[{"source":"accelerometer","outputs":[{"x":"accX"},{"y":"accY"},{"z":"accZ"},{"abs":"acc"},{"t":"acc_time"}]}]}"#;

/// The made-up phone: 100 samples a second since `from`, all the same.
struct Phone {
    config: String,
    from: Instant,
    /// Not measuring: no samples.
    paused: bool,
    chunked: bool,
    asked: Vec<String>,
}

fn phone(p: Phone) -> (u16, Arc<Mutex<Phone>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let p = Arc::new(Mutex::new(p));
    let q = p.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let mut req = Vec::new();
            let mut b = [0u8; 2048];
            while head_end(&req).is_none() {
                match s.read(&mut b) {
                    Ok(n) if n > 0 => req.extend_from_slice(&b[..n]),
                    _ => break,
                }
            }
            let req = String::from_utf8_lossy(&req).into_owned();
            let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
            let mut p = q.lock().unwrap();
            p.asked.push(path.clone());
            let text = if path == "/config" {
                p.config.clone()
            } else {
                p.samples(&path)
            };
            let _ = if p.chunked {
                let (a, b) = text.split_at(text.len() / 2);
                write!(
                    s,
                    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{a}\r\n{:x}\r\n{b}\r\n0\r\n\r\n",
                    a.len(),
                    b.len()
                )
            } else {
                write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{text}",
                    text.len()
                )
            };
        }
    });
    (port, p)
}

impl Phone {
    fn new() -> Phone {
        Phone {
            config: CONFIG.into(),
            from: Instant::now(),
            paused: false,
            chunked: false,
            asked: vec![],
        }
    }
    fn samples(&self, path: &str) -> String {
        let since: Option<f64> = path
            .split("acc_time=")
            .nth(1)
            .and_then(|s| s.split('&').next())
            .and_then(|s| s.parse().ok());
        let now = (self.from.elapsed().as_secs_f64() * 100.0) as i64;
        let first = since.map_or(now, |s| (s * 100.0).round() as i64 + 1);
        let times: Vec<f64> = if self.paused {
            vec![]
        } else {
            (first..=now).map(|i| i as f64 / 100.0).collect()
        };
        let all = |v: f64| {
            let mut a = vec![Some(v); times.len()];
            // one value the phone could not give
            if let (Some(i), true) = (times.iter().position(|t| (t - 0.5).abs() < 1e-9), v == 3.0) {
                a[i] = None;
            }
            serde_json::json!({ "size": 0, "updateMode": "partial", "buffer": a })
        };
        serde_json::json!({
            "buffer": {"accX": all(3.0), "accY": all(0.0), "accZ": all(9.34),
                       "acc_time": {"size": 0, "updateMode": "partial", "buffer": times}},
            "status": {"session": "a", "measuring": !self.paused, "timedRun": false, "countDown": 0}
        })
        .to_string()
    }
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < until, "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The samples of a drive go to a file of their own, on the drive's clock, with the source, the rate and the mounting named;
/// only the documented reads are asked of the phone.
#[test]
fn a_phones_samples_are_kept_beside_the_drive() {
    for chunked in [false, true] {
        let dir = crate::TestDir::new(&format!("accel-{chunked}"));
        let (port, p) = phone(Phone {
            chunked,
            ..Phone::new()
        });
        let mount = Mount::parse("x=right, y=forward, z=up").unwrap();
        let f = Follower::start(&format!("phyphox:127.0.0.1:{port}"), Some(mount)).unwrap();
        let drive = dir.join("drive-1.csv");
        let zero = Instant::now();
        f.begin(&drive, zero);
        let file = file_for(&drive);
        wait("no samples", || {
            std::fs::read_to_string(&file).is_ok_and(|t| t.lines().count() > 200)
        });
        let took = zero.elapsed().as_secs_f64();
        let said = f.end().unwrap();
        assert!(said.contains("Acceleration/drive-1-accel.csv"), "{said}");
        let text = std::fs::read_to_string(&file).unwrap();
        for line in [
            "# source: phyphox on a phone",
            "# mounting in the vehicle: x right, y forward, z up",
            "time_s,\"Acceleration x [m/s²]\",\"Acceleration y [m/s²]\",\"Acceleration z [m/s²]\"",
        ] {
            assert!(text.lines().any(|l| l == line), "{line}: {text:.900}");
        }
        // (the sample with a value missing is left out of it)
        assert!(
            ["99", "100"]
                .iter()
                .any(|r| text.contains(&format!("# rate: about {r} samples a second"))),
            "{text:.400}"
        );
        assert!(!text.contains("127.0.0.1"), "no address in the file");
        let rows: Vec<Vec<f64>> = text
            .lines()
            .filter(|l| !l.starts_with(['#', 't']))
            .map(|l| l.split(',').map(|v| v.parse().unwrap()).collect())
            .collect();
        assert!(rows.windows(2).all(|w| w[1][0] > w[0][0]));
        assert!(rows[0][0] >= 0.0 && rows.last().unwrap()[0] <= took + 0.1);
        assert!(rows.iter().all(|r| r[1..] == [3.0, 0.0, 9.34]));
        // the phone's clock against this computer's: each sample is due at its own time after the phone's start
        let start = zero - p.lock().unwrap().from;
        let late = rows[0][0] + start.as_secs_f64();
        let off = late * 100.0 - (late * 100.0).round();
        assert!(off.abs() <= 0.5, "{off}");
        drop(f);
        let asked = p.lock().unwrap().asked.clone();
        assert!(
            asked
                .iter()
                .all(|a| a == "/config" || a.starts_with("/get?")),
            "{asked:?}"
        );
        assert!(asked
            .iter()
            .any(|a| a.contains("accX=") && a.contains("%7Cacc_time")));
    }
}

/// Nothing measured: no file, and it is said with why.
#[test]
fn a_missing_sensor_is_said_and_leaves_no_file() {
    let dir = crate::TestDir::new("accel-none");
    let (port, _p) = phone(Phone {
        paused: true,
        ..Phone::new()
    });
    let f = Follower::start(&format!("phyphox:127.0.0.1:{port}"), None).unwrap();
    let drive = dir.join("drive-1.csv");
    f.begin(&drive, Instant::now());
    std::thread::sleep(Duration::from_millis(700));
    let said = f.end().unwrap();
    assert!(
        said.contains("none came") && said.contains("press play"),
        "{said}"
    );
    assert!(!file_for(&drive).exists());
    // nothing listening on the port at all
    let gone = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let why = Follower::start(&format!("phyphox:{gone}"), None)
        .err()
        .unwrap();
    assert!(why.contains("Allow remote access"), "{why}");
}

#[test]
fn only_the_accelerometer_with_gravity_is_taken() {
    assert_eq!(
        buffers_in(CONFIG).unwrap(),
        ["accX", "accY", "accZ", "acc_time"].map(String::from)
    );
    let linear = CONFIG.replace("\"accelerometer\"", "\"linear_acceleration\"");
    assert!(buffers_in(&linear).unwrap_err().contains("gravity"));
    let other = CONFIG.replace("\"accelerometer\"", "\"gyroscope\"");
    assert!(buffers_in(&other)
        .unwrap_err()
        .contains("Acceleration with g"));
    let part = CONFIG.replace(r#"{"t":"acc_time"}"#, "{}");
    assert!(buffers_in(&part).is_err() && buffers_in("<html>").is_err());
}

#[test]
fn a_resting_sensor_reads_the_earths_acceleration() {
    let mut src = Source::open("sim").unwrap().0;
    let r = Rest::of(&listen(&mut src, 0.6).unwrap()).unwrap();
    assert!(r.good() && (r.all - G).abs() < 1e-9 && (r.rate - 100.0).abs() < 1.0);
    let still = |xyz: [f64; 3]| -> Vec<Sample> {
        (0..100)
            .map(|i| Sample {
                t: f64::from(i) / 100.0,
                xyz,
            })
            .collect()
    };
    // tilted, still at rest; one in g, and one that takes gravity out, are not right
    assert!(Rest::of(&still([5.66, 0.0, 8.01])).unwrap().good());
    assert!(!Rest::of(&still([0.0, 0.0, 1.0])).unwrap().good());
    assert!(!Rest::of(&still([0.0, 0.0, 0.0])).unwrap().good());
    let mut shaken = still([0.0, 0.0, G]);
    for (i, s) in shaken.iter_mut().enumerate() {
        s.xyz[2] += if i % 2 == 0 { 2.0 } else { -2.0 };
    }
    assert!(!Rest::of(&shaken).unwrap().good());
    assert!(Rest::of(&[]).is_none());
}

#[test]
fn a_mounting_is_one_a_phone_can_have() {
    let m = Mount::parse("x=right,y=forward,z=up").unwrap();
    assert_eq!(m.words(), "x right, y forward, z up");
    assert!(m.fits([0.1, -0.2, 9.8]) && !m.fits([0.0, 9.8, 0.1]) && !m.fits([0.0, 0.0, -9.8]));
    // upright on the dash, its screen to the rear
    assert!(Mount::parse("x=right,y=up,z=back")
        .unwrap()
        .fits([0.0, 9.8, 0.0]));
    for bad in [
        "",
        "x=right",
        "x=right,y=forward,z=down",
        "x=up,y=up,z=up",
        "x=right,x=left,z=up",
        "x=right,y=ahead,z=up",
    ] {
        assert!(Mount::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_clock_that_begins_again_is_measured_again() {
    let mut c = Clock::default();
    for i in 0..SETTLE {
        let late = if i == 3 { 0.01 } else { 0.05 };
        c.see(10.0 + i as f64, 100.0 + i as f64 + late);
    }
    assert!((c.offset.unwrap() - 90.01).abs() < 1e-9);
    // known now: a later poll does not move it
    assert!(c.see(20.0, 109.0));
    assert!((c.offset.unwrap() - 90.01).abs() < 1e-9);
    assert!(!c.see(0.5, 120.0), "cleared on the phone");
}
