fn main() {
    if let Err(error) = yoda_web::run() {
        eprintln!("yoda-viewer failed to start: {error:?}");
        std::process::exit(1);
    }
}
