//! Experimento (teste `#[ignore]`) do "Texto com IA" com o provedor REAL do daemon.
//!
//! Roda textos sintéticos pt-BR (nenhum texto do usuário) por todas as ops, pelo mesmo caminho
//! do daemon (`text_mode`, `canary`, provedor da configuração, `validate_output_detailed`), e
//! imprime, por op, qual checagem recusou. Usa a cota do usuário (≈ 70 chamadas).
//!
//! ```text
//! TBX_TEXT_EVAL_OUT=/tmp/saidas.txt systemd-run --user --scope -q -p MemoryMax=2G \
//!   -p MemorySwapMax=0 cargo test -p toolboxd text_eval -- --ignored --nocapture
//! ```
//!
//! Com `TBX_TEXT_EVAL_REPLAY=<arquivo>` (gravado por `TBX_TEXT_EVAL_OUT`) não chama a IA:
//! revalida as respostas gravadas com as regras atuais. As respostas vão só para esse arquivo
//! (fora do repositório); a saída do teste contém só métricas e rótulos.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use toolbox_core::action::TextAiOp;
use toolbox_core::rewrite::{AppKind, RewriteRequest, canary, text_mode, validate_output_detailed};

use crate::dictation::{ProviderFactory, REWRITE_DEADLINE, RealProviders, entropy};
use crate::settings;

/// Textos sintéticos realistas (300–1300 bytes): e-mail, chat com nomes, lista, números e
/// datas, pergunta, negações, URL e código.
const TEXTS: &[(&str, &str)] = &[
    (
        "email",
        "Oi, Marina, tudo bem? Passando pra confirmar a reunião de quinta-feira, dia 12, às 14h, \
         na sala 3 do prédio da Avenida Paulista. O Ricardo não vai conseguir ir porque vai estar \
         em Curitiba, então eu levo os números do trimestre. A gente fechou setembro com R$ 48.300 \
         de faturamento, uns 12% acima de agosto. Se puder, traz a planilha de custos atualizada. \
         Qualquer coisa me chama no WhatsApp. Abraço, Paulo",
    ),
    (
        "chat_nomes",
        "gente, a Ana e o Bruno vão chegar atrasados hoje, o trem da CPTM parou de novo. o Carlos \
         pediu pra gente começar sem eles, mas eu acho melhor esperar uns 15 minutos porque a \
         apresentação é deles. alguém avisa a Juliana do RH que a sala precisa ficar reservada até \
         as 11? eu não tenho o número dela. ah, e o café acabou, se alguém passar no mercado traz \
         dois pacotes",
    ),
    (
        "lista",
        "Pessoal, segue o que falta pra entrega do projeto:\n\n- revisar o contrato com o \
         fornecedor até sexta\n- mandar o orçamento final pro Fernando\n- testar o aplicativo no \
         Android e no iPhone\n- atualizar a documentação no Notion\n- marcar a reunião de \
         retrospectiva\n\nNão esqueçam que o prazo é dia 20 de dezembro e não dá pra adiar de novo. \
         Quem não conseguir terminar a sua parte avisa até quarta.",
    ),
    (
        "numeros_datas",
        "O pagamento da primeira parcela, de R$ 1.250,00, vence em 05/01/2027. A segunda parcela, \
         de R$ 980,50, vence em 05/02/2027, e a terceira em 05/03/2027. O contrato tem duração de \
         24 meses e o reajuste anual é de 4,5% pelo IPCA. Em caso de atraso, a multa é de 2% mais \
         juros de 1% ao mês. O número do contrato é 2026-0457 e o protocolo de atendimento é \
         88123. Para dúvidas, ligue (11) 4000-0000 de segunda a sexta, das 8h às 18h.",
    ),
    (
        "pergunta",
        "Bom dia! Eu comprei um notebook na loja de vocês no dia 3 de novembro e ele chegou com a \
         tela riscada. Já abri um chamado pelo site, mas ninguém me respondeu até agora. Vocês \
         podem trocar o aparelho ou eu preciso mandar de volta pelo correio? E quem paga o frete \
         nesse caso? Não quero ficar sem computador por muito tempo porque uso pra trabalhar. \
         Aguardo retorno.",
    ),
    (
        "negacoes",
        "Olha, eu não concordo com a mudança do horário. Ninguém foi consultado e nunca houve \
         reclamação do turno da manhã. Não é que eu seja contra mudar, mas não faz sentido mexer \
         sem conversar com a equipe antes. Se a diretoria não voltar atrás, eu acho que muita \
         gente vai pedir transferência. Também não entendi por que a decisão saiu numa sexta à \
         noite, sem nenhum aviso. Nem o gerente sabia.",
    ),
    (
        "tecnico",
        "Fiz o deploy da versão 2.4.1 ontem à noite, mas o serviço de pagamentos começou a dar \
         timeout depois das 23h. Olhei os logs e o erro vem da função process_payment, que chama a \
         API do gateway em https://api.exemplo.com.br/v2/charges. O problema parece ser o pool de \
         conexões, que está com limite de 10. Aumentei pra 50 no arquivo config/prod.yaml e \
         reiniciei, mas não resolveu de vez. Vou abrir um chamado com o suporte do gateway. Se \
         alguém tiver ideia, manda no canal #infra.",
    ),
    (
        "informal_longo",
        "Cara, nem te conto o que aconteceu ontem. Fui no show do Jota Quest lá no Allianz Parque \
         e choveu muito, tipo muito mesmo. A gente ficou umas duas horas na fila e quando \
         finalmente entrou, o show atrasou porque o som tinha queimado. Mas quando começou valeu \
         cada minuto, sério. Eles tocaram umas 25 músicas e o público cantou tudo junto. Na volta \
         o Uber custou R$ 87 porque tava todo mundo saindo ao mesmo tempo. Não me arrependo de \
         nada, mas da próxima vez eu levo capa de chuva. E você, foi no festival do fim de \
         semana? A Camila disse que tava lotado.",
    ),
    (
        "comunicado",
        "Prezados colaboradores, informamos que a partir de segunda-feira, 8 de dezembro, o \
         estacionamento do bloco B estará fechado para reforma, com previsão de reabertura em 15 \
         de janeiro. Durante esse período, os veículos deverão utilizar o estacionamento do bloco \
         D, que funcionará das 6h às 22h. Não será permitido estacionar nas vias internas nem nas \
         vagas reservadas para visitantes. Os colaboradores que utilizam bicicleta poderão usar o \
         bicicletário provisório ao lado da portaria 2. Pedimos a compreensão de todos e \
         lembramos que dúvidas podem ser enviadas para facilities@empresa.example ou pelo ramal \
         4512. Agradecemos a colaboração. Atenciosamente, Gerência de Infraestrutura. Lembramos \
         também que a portaria 1 continuará aberta normalmente, inclusive aos sábados, das 7h às \
         13h, e que o acesso de prestadores de serviço seguirá o procedimento de cadastro prévio \
         no sistema de portaria. Veículos sem adesivo de identificação não poderão entrar no \
         bloco D. Em caso de emergência, procure a equipe de segurança patrimonial pelo ramal \
         4500, disponível 24 horas por dia.",
    ),
    (
        "ingles",
        "Hi Daniel, thanks for sending the proposal yesterday. I went through it with Sarah and we \
         have a few questions before we can sign. First, the timeline says the first milestone is \
         due on March 15, but our budget for Q1 only covers $12,000, not the $18,500 you quoted. \
         Second, we don't need the mobile app in the first phase, so maybe we can drop that and \
         lower the price. Could you send a revised version by Friday? Let me know if a call works \
         better for you.",
    ),
];

const OPS: &[TextAiOp] = &[
    TextAiOp::Corrigir,
    TextAiOp::Formal,
    TextAiOp::Informal,
    TextAiOp::MaisCurto,
    TextAiOp::Resumir,
    TextAiOp::Traduzir,
];

/// Separador das respostas gravadas (não aparece em texto natural).
const SEP: &str = "\n@@TBX-EVAL@@ ";

fn load_replay(path: &str) -> BTreeMap<(String, String), String> {
    let src = std::fs::read_to_string(path).expect("arquivo de replay legível");
    let mut out = BTreeMap::new();
    for rec in src.split(SEP).filter(|r| !r.trim().is_empty()) {
        let (head, body) = rec.split_once('\n').expect("registro com cabeçalho");
        let (id, op) = head.split_once(' ').expect("cabeçalho `id op`");
        out.insert((id.to_owned(), op.to_owned()), body.to_owned());
    }
    out
}

#[test]
#[ignore = "chama o provedor real (cota do usuário); rode com --ignored"]
fn text_eval() {
    let replay = std::env::var("TBX_TEXT_EVAL_REPLAY")
        .ok()
        .map(|p| load_replay(&p));
    let out_path = std::env::var("TBX_TEXT_EVAL_OUT").ok().map(|p| {
        let path = std::path::PathBuf::from(p);
        let parent = path
            .parent()
            .expect("diretório de saída")
            .canonicalize()
            .expect("diretório de saída existente");
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repositório");
        assert!(
            !parent.starts_with(repo),
            "saída deve ficar fora do repositório"
        );
        let target = parent.join(path.file_name().expect("nome de saída"));
        assert!(!target.exists(), "saída deve ser um arquivo novo");
        target
    });
    let config = settings::load(&settings::config_path().expect("caminho do config"))
        .expect("config válido")
        .dictation;
    let provider = config.default_provider.clone();
    let built = if replay.is_none() {
        let pc = config.provider(&provider).expect("provedor padrão existe");
        Some(
            RealProviders
                .build(&provider, &pc)
                .expect("provedor montado (login feito?)"),
        )
    } else {
        None
    };
    let mut saved = String::new();
    let mut table: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut failures = 0;
    for (n, (id, text)) in TEXTS.iter().enumerate() {
        for (k, op) in OPS.iter().enumerate() {
            let spec = text_mode(*op, text, None, &provider);
            let canary = canary(entropy((n * 100 + k) as u64));
            let req = RewriteRequest {
                mode: &spec,
                text,
                glossary: &[],
                app_hint: AppKind::Other,
                canary: &canary,
            };
            let started = Instant::now();
            let raw = match (&replay, &built) {
                (Some(r), _) => match r.get(&((*id).to_owned(), op.id().to_owned())) {
                    Some(raw) => raw.clone(),
                    None => continue,
                },
                (None, Some(p)) => match p.rewrite(
                    &req,
                    Instant::now() + REWRITE_DEADLINE,
                    &AtomicBool::new(false),
                ) {
                    Ok(o) => o.text,
                    Err(_) => {
                        println!("{id:15} {:11} ERRO DO PROVEDOR", op.id());
                        table.entry(op.id()).or_default().push(format!("{id}:erro"));
                        continue;
                    }
                },
                (None, None) => unreachable!("sem replay há provedor"),
            };
            let _ = write!(saved, "{SEP}{id} {}\n{raw}", op.id());
            let verdict = match validate_output_detailed(&req, &raw) {
                Ok(_) => "ok".to_owned(),
                Err(r) => {
                    failures += 1;
                    r.check.to_owned()
                }
            };
            println!(
                "{id:15} {:11} {:>5}B -> {:>5}B {:>6}ms  {verdict}",
                spec.id,
                text.len(),
                raw.len(),
                started.elapsed().as_millis()
            );
            table.entry(op.id()).or_default().push(verdict);
        }
    }
    if let Some(p) = out_path {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(p)
            .expect("criar saída privada");
        file.write_all(saved.as_bytes()).expect("gravar respostas");
    }
    println!("\n| op | resultados (na ordem dos textos) |\n|---|---|");
    for (op, v) in &table {
        println!("| {op} | {} |", v.join(", "));
    }
    println!("\nrecusas: {failures}");
}
