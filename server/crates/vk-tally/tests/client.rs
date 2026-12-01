//! The client against a stand-in Tally on a local port.

use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::routing::get;
use vk_tally::{Product, TallyClient, TallyError};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

async fn serve(app: Router) -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    port
}

#[tokio::test]
async fn reads_product_companies_and_errors() {
    let app = Router::new().route(
        "/",
        get(|| async { "<RESPONSE>TallyPrime Server is Running</RESPONSE>" }).post(|body: Bytes| async move {
            let req = vk_tally::xml::decode(&body);
            if req.contains("<ID>VkCompanies</ID>") {
                "<ENVELOPE><BODY><DATA><COLLECTION><COMPANY NAME=\"Demo Traders\"><GUID>c-1</GUID><BOOKSFROM>20240401</BOOKSFROM><ALTMSTID> 120</ALTMSTID><ALTVCHID> 4500</ALTVCHID></COMPANY></COLLECTION></DATA></BODY></ENVELOPE>".to_string()
            } else if req.contains("Missing Co") {
                fixture("company_not_loaded.xml")
            } else if req.contains("Lakshmi") {
                // A non-English (or here, non-ASCII) request must still arrive readable.
                fixture("erp9_vouchers.xml")
            } else {
                fixture("prime_vouchers.xml")
            }
        }),
    );
    let port = serve(app).await;
    let c = TallyClient::new("127.0.0.1", port, Duration::from_secs(5)).unwrap();
    assert_eq!(c.ping().await.unwrap(), Product::TallyPrime);

    let cos = c.companies().await.unwrap();
    assert_eq!(cos[0].name, "Demo Traders");
    assert_eq!(
        (cos[0].alter_master_id, cos[0].alter_voucher_id),
        (120, 4500)
    );
    assert_eq!(cos[0].books_from.as_deref(), Some("2024-04-01"));
    assert_eq!(
        c.company("x", Some("c-1")).await.unwrap().name,
        "Demo Traders"
    );
    assert!(matches!(
        c.company("Other", None).await,
        Err(TallyError::CompanyNotLoaded(_))
    ));

    let v = c
        .vouchers("Demo Traders", "2024-04-01", "2025-03-31", Some(10))
        .await
        .unwrap();
    assert_eq!(v[0].guid, "vv-0001");
    let v = c
        .vouchers("Lakshmi ಕನ್ನಡ", "2024-04-01", "2025-03-31", None)
        .await
        .unwrap();
    assert_eq!(v[0].guid, "vv-0002");

    let e = c
        .vouchers("Missing Co", "2024-04-01", "2025-03-31", None)
        .await
        .unwrap_err();
    assert_eq!(e.code(), "tally_company_not_loaded");
}

#[tokio::test]
async fn tally_not_running_is_a_clear_error() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let c = TallyClient::new("127.0.0.1", port, Duration::from_secs(2)).unwrap();
    assert_eq!(c.ping().await.unwrap_err().code(), "tally_not_running");
    assert!(TallyClient::new("bad host/../x", 9000, Duration::from_secs(1)).is_err());
}

#[tokio::test]
async fn something_else_on_the_port_is_not_tally() {
    let port = serve(Router::new().route("/", get(|| async { "<html>router login</html>" }))).await;
    let c = TallyClient::new("localhost", port, Duration::from_secs(2)).unwrap();
    assert_eq!(c.ping().await.unwrap_err().code(), "tally_bad_reply");
}
