//! Binário da janela de configurações; o código vive na biblioteca do pacote.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    toolbox_settings::run_settings()
}
