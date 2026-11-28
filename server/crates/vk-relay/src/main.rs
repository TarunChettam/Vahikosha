//! vahikosha-relay
//!
//!   vahikosha-relay make-certs --host relay.example.in --out DIR
//!       makes the relay's private certificate authority (ca.crt.pem, given to office servers)
//!       and the relay's own certificate and key (relay.crt.pem, relay.key.pem)
//!   vahikosha-relay run --cert relay.crt.pem --key relay.key.pem --domain r.example.in
//!                       [--phones 0.0.0.0:443] [--offices 0.0.0.0:7443]
//!
//! Keep relay.key.pem readable only by the account that runs the relay.

use std::path::PathBuf;

use vk_relay::{Limits, Relay, RelayConfig, make_certs, office_port_tls};

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn need(args: &[String], name: &str) -> String {
    arg(args, name).unwrap_or_else(|| {
        eprintln!("{name} is required");
        std::process::exit(2)
    })
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("make-certs") => {
            let host = need(&args, "--host");
            let out = PathBuf::from(need(&args, "--out"));
            let c = make_certs(&host).unwrap_or_else(|e| {
                eprintln!("could not make certificates: {e}");
                std::process::exit(1)
            });
            std::fs::create_dir_all(&out).expect("output folder");
            for (name, body) in [
                ("ca.crt.pem", &c.ca_pem),
                ("relay.crt.pem", &c.cert_pem),
                ("relay.key.pem", &c.key_pem),
            ] {
                let p = out.join(name);
                if p.exists() {
                    eprintln!("{} already exists; not replacing it", p.display());
                    std::process::exit(1);
                }
                std::fs::write(&p, body).expect("write certificate");
            }
            println!(
                "Made ca.crt.pem, relay.crt.pem and relay.key.pem in {}",
                out.display()
            );
        }
        Some("run") => {
            let cert = std::fs::read_to_string(need(&args, "--cert")).expect("read --cert");
            let key = std::fs::read_to_string(need(&args, "--key")).expect("read --key");
            let domain = need(&args, "--domain").to_ascii_lowercase();
            let phones = arg(&args, "--phones").unwrap_or_else(|| "0.0.0.0:443".into());
            let offices = arg(&args, "--offices").unwrap_or_else(|| "0.0.0.0:7443".into());
            let tls = office_port_tls(&cert, &key).unwrap_or_else(|e| {
                eprintln!("bad relay certificate or key: {e}");
                std::process::exit(1)
            });
            let relay = Relay::new(RelayConfig {
                phone_domain: domain,
                office_tls: tls,
                limits: Limits::default(),
            });
            let pl = tokio::net::TcpListener::bind(&phones)
                .await
                .expect("bind phone port");
            let ol = tokio::net::TcpListener::bind(&offices)
                .await
                .expect("bind office port");
            tracing::info!(%phones, %offices, "Vahikosha relay running");
            tokio::join!(relay.serve_phones(pl), relay.serve_offices(ol));
        }
        _ => {
            eprintln!(
                "usage: vahikosha-relay make-certs --host H --out DIR | run --cert C --key K --domain D [--phones A] [--offices A]"
            );
            std::process::exit(2);
        }
    }
}
