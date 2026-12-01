#![allow(non_snake_case)]

#[cfg(feature = "server")]
fn main() {
    if let Err(error) = yoda_web::run() {
        eprintln!("yoda-web failed to start: {error:?}");
        std::process::exit(1);
    }
}

#[cfg(not(feature = "server"))]
fn main() {
    dioxus::launch(yoda_ui::RootApp);
}
