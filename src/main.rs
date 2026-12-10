use axum::{routing::get, Router};

#[tokio::main]
async fn main() {
    let app = Router::new().route("/", get(index));
    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000")
        .await
        .expect("bind 0.0.0.0:3000");
    println!("{} listening on http://{}", env!("CARGO_PKG_NAME"), listener.local_addr().expect("listener address"));
    axum::serve(listener, app).await.expect("serve");
}

async fn index() -> &'static str {
    concat!(env!("CARGO_PKG_NAME"), ": ok")
}
