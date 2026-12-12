//! Binário do Estúdio; o código vive na biblioteca do pacote (`studio`).

fn main() {
    if let Err(e) = toolbox_settings::run_studio() {
        eprintln!("{e}");
        std::process::exit(2);
    }
}
