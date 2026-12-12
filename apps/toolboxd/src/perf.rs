//! Orçamento de desempenho do serviço parado: leitura de `/proc/<pid>` e cálculo.
//!
//! Usado pelo `toolboxd doctor` e, incluído por `#[path]`, pelo teste `tests/perf_budget.rs`.
//! Só lê `comm`, `status` e `stat`: nada de linha de comando, ambiente ou arquivos abertos.
//!
//! "Despertar" é uma troca de contexto voluntária (a thread dormiu e foi acordada). A contagem
//! não depende da carga da máquina, ao contrário das trocas involuntárias, que ficam de fora.
//! Thread que nasce e morre dentro da janela não é vista nos despertares (só na CPU).

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::time::Duration;

/// Limites do serviço parado (Task 13 da leva 3). Medição de referência em
/// `docs/research/18-desempenho.md`: ajuste aqui junto com uma medição nova.
pub const BUDGET: Budget = Budget {
    // Residente mais swap: página mandada para o swap continua sendo memória do serviço.
    memory_kib: 20 * 1024,
    wakeups_per_sec: 10.0,
    cpu_percent: 1.0,
};

/// `USER_HZ`: a unidade de `utime`/`stime` em `/proc`, 100 em x86 e ARM.
const TICKS_PER_SEC: f64 = 100.0;
/// Threads da captura (`comm` cortado em 15 bytes), que só acordam com o mouse.
const CAPTURE: &str = "toolbox-input";
const CAPTURE_THREADS: [&str; 2] = [CAPTURE, "toolbox-input-w"];
/// Sem prazo pendente a captura dorme no `poll`: acima disto, trata-se como mouse em movimento.
/// Ponto cego: uma regressão que faça a `toolbox-input` acordar sozinha (polling) não vira AVISO
/// no `doctor`, e o teste de integração também não a vê, porque o `--no-devices` não cria a
/// captura. Só a taxa escrita na linha ("captura fora da conta") a denuncia, com o mouse parado.
const MOUSE_MOVING_PER_SEC: f64 = 1.0;

#[derive(Debug, Clone, Copy)]
pub struct Budget {
    pub memory_kib: u64,
    pub wakeups_per_sec: f64,
    pub cpu_percent: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Thread {
    pub name: String,
    pub wakeups: u64,
    pub ticks: u64,
}

/// Foto do processo num instante.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sample {
    pub rss_kib: u64,
    /// Parte anônima do residente (heap e pilhas), sem as páginas do executável e das bibliotecas.
    pub anon_kib: u64,
    pub swap_kib: u64,
    /// `utime + stime` do processo (inclui threads que já terminaram).
    pub ticks: u64,
    pub threads: BTreeMap<u32, Thread>,
}

/// Consumo entre duas fotos.
#[derive(Debug, Clone, PartialEq)]
pub struct Usage {
    pub rss_kib: u64,
    pub anon_kib: u64,
    pub swap_kib: u64,
    pub threads: usize,
    pub cpu_percent: f64,
    /// Soma dos despertares por segundo, sem a captura quando o mouse andou.
    pub wakeups_per_sec: f64,
    /// `(thread, despertares/s)` das que acordaram, da que mais acorda para a que menos.
    pub by_thread: Vec<(String, f64)>,
    /// Despertares/s da captura deixados de fora da soma (e a CPU dela também).
    pub mouse_moving: Option<f64>,
}

/// `dir` é `/proc/<pid>`. Thread que termina durante a leitura é ignorada.
pub fn read(dir: &Path) -> io::Result<Sample> {
    let status = std::fs::read_to_string(dir.join("status"))?;
    let mut sample = Sample {
        rss_kib: field(&status, "VmRSS:"),
        anon_kib: field(&status, "RssAnon:"),
        swap_kib: field(&status, "VmSwap:"),
        ticks: ticks(&std::fs::read_to_string(dir.join("stat"))?),
        threads: BTreeMap::new(),
    };
    for entry in std::fs::read_dir(dir.join("task"))? {
        let Ok(entry) = entry else { continue };
        let Some(tid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        let file = |name| std::fs::read_to_string(entry.path().join(name));
        let (Ok(comm), Ok(status), Ok(stat)) = (file("comm"), file("status"), file("stat")) else {
            continue;
        };
        let thread = Thread {
            name: comm.trim_end().to_owned(),
            wakeups: field(&status, "voluntary_ctxt_switches:"),
            ticks: ticks(&stat),
        };
        sample.threads.insert(tid, thread);
    }
    Ok(sample)
}

/// Primeiro número da linha `key` de um `status`; 0 se não houver.
fn field(status: &str, key: &str) -> u64 {
    status
        .lines()
        .find_map(|l| l.strip_prefix(key))
        .and_then(|v| v.split_whitespace().next()?.parse().ok())
        .unwrap_or(0)
}

/// `utime + stime` (campos 14 e 15). O nome (campo 2) pode ter espaço e `)`.
fn ticks(stat: &str) -> u64 {
    let after_name = stat.rsplit_once(')').map_or("", |(_, rest)| rest);
    after_name
        .split_whitespace()
        .skip(11)
        .take(2)
        .filter_map(|v| v.parse::<u64>().ok())
        .sum()
}

pub fn usage(before: &Sample, after: &Sample, elapsed: Duration) -> Usage {
    let secs = elapsed.as_secs_f64().max(f64::EPSILON);
    let mut wakeups: BTreeMap<&str, u64> = BTreeMap::new();
    let mut capture_ticks = 0;
    for (tid, now) in &after.threads {
        // Thread nova na janela conta desde o nascimento.
        let old = before.threads.get(tid);
        let woke = now.wakeups.saturating_sub(old.map_or(0, |t| t.wakeups));
        *wakeups.entry(&now.name).or_default() += woke;
        if CAPTURE_THREADS.contains(&now.name.as_str()) {
            capture_ticks += now.ticks.saturating_sub(old.map_or(0, |t| t.ticks));
        }
    }
    let rate = |count: u64| count as f64 / secs;
    let capture = rate(wakeups.get(CAPTURE).copied().unwrap_or(0));
    let mouse_moving = (capture > MOUSE_MOVING_PER_SEC).then_some(capture);
    let skip = |name: &str| mouse_moving.is_some() && CAPTURE_THREADS.contains(&name);
    let total = wakeups
        .iter()
        .filter(|(name, _)| !skip(name))
        .map(|(_, count)| count)
        .sum();
    let mut ticks = after.ticks.saturating_sub(before.ticks);
    if mouse_moving.is_some() {
        ticks = ticks.saturating_sub(capture_ticks);
    }
    let mut by_thread: Vec<(String, f64)> = wakeups
        .into_iter()
        .filter(|&(name, count)| count > 0 && !skip(name))
        .map(|(name, count)| (name.to_owned(), rate(count)))
        .collect();
    by_thread.sort_by(|a, b| b.1.total_cmp(&a.1));
    Usage {
        rss_kib: after.rss_kib,
        anon_kib: after.anon_kib,
        swap_kib: after.swap_kib,
        threads: after.threads.len(),
        cpu_percent: ticks as f64 / TICKS_PER_SEC / secs * 100.0,
        wakeups_per_sec: rate(total),
        by_thread,
        mouse_moving,
    }
}

fn mib(kib: u64) -> f64 {
    kib as f64 / 1024.0
}

impl Usage {
    /// Texto com os números medidos.
    pub fn summary(&self) -> String {
        let mut out = format!(
            "{:.1} MiB residentes + {:.1} MiB em swap, {:.1} despertares/s, {:.1}% de CPU, {} threads",
            mib(self.rss_kib),
            mib(self.swap_kib),
            self.wakeups_per_sec,
            self.cpu_percent,
            self.threads,
        );
        if !self.by_thread.is_empty() {
            let each: Vec<String> = self
                .by_thread
                .iter()
                .map(|(name, rate)| format!("{name} {rate:.1}/s"))
                .collect();
            out.push_str(&format!(" ({})", each.join(", ")));
        }
        if let Some(rate) = self.mouse_moving {
            out.push_str(&format!(
                "; mouse em movimento, captura fora da conta ({rate:.1}/s)"
            ));
        }
        out
    }

    /// O que passou do limite; vazio = dentro do orçamento.
    pub fn over(&self, budget: Budget) -> Vec<String> {
        let mut over = Vec::new();
        let memory = self.rss_kib + self.swap_kib;
        if memory > budget.memory_kib {
            over.push(format!(
                "memória {:.1} MiB (limite {:.0})",
                mib(memory),
                mib(budget.memory_kib)
            ));
        }
        if self.wakeups_per_sec > budget.wakeups_per_sec {
            let busiest = self.by_thread.first().map_or_else(String::new, |(n, r)| {
                format!("; quem mais acorda: {n}, {r:.1}/s")
            });
            over.push(format!(
                "{:.1}/s de despertares (limite {:.0}{busiest})",
                self.wakeups_per_sec, budget.wakeups_per_sec
            ));
        }
        if self.cpu_percent > budget.cpu_percent {
            over.push(format!(
                "{:.1}% de CPU (limite {:.0}%)",
                self.cpu_percent, budget.cpu_percent
            ));
        }
        over
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(ticks: u64, threads: &[(u32, &str, u64, u64)]) -> Sample {
        Sample {
            rss_kib: 9 * 1024,
            anon_kib: 1024,
            swap_kib: 1024,
            ticks,
            threads: threads
                .iter()
                .map(|&(tid, name, wakeups, ticks)| {
                    let name = name.to_owned();
                    (
                        tid,
                        Thread {
                            name,
                            wakeups,
                            ticks,
                        },
                    )
                })
                .collect(),
        }
    }

    const TEN: Duration = Duration::from_secs(10);

    #[test]
    fn reads_memory_cpu_and_voluntary_switches_from_proc() {
        let dir = std::env::temp_dir().join(format!("toolbox-perf-{}", std::process::id()));
        let task = dir.join("task/7");
        std::fs::create_dir_all(&task).expect("fixture");
        // O nome entre parênteses pode ter espaço e `)`.
        let stat = "7 (a) b) S 1 1 1 0 -1 0 0 0 0 0 30 12 0 0 20 0 1 0 5";
        std::fs::write(dir.join("stat"), stat).expect("fixture");
        std::fs::write(
            dir.join("status"),
            "VmRSS:\t  900 kB\nRssAnon:\t  300 kB\nVmSwap:\t 100 kB\n",
        )
        .expect("fixture");
        std::fs::write(task.join("comm"), "toolbox-ipc\n").expect("fixture");
        std::fs::write(task.join("stat"), stat).expect("fixture");
        std::fs::write(
            task.join("status"),
            "voluntary_ctxt_switches:\t55\nnonvoluntary_ctxt_switches:\t99\n",
        )
        .expect("fixture");
        let got = read(&dir);
        std::fs::remove_dir_all(&dir).expect("limpeza");
        let mut want = sample(42, &[(7, "toolbox-ipc", 55, 42)]);
        (want.rss_kib, want.anon_kib, want.swap_kib) = (900, 300, 100);
        assert_eq!(got.expect("lê"), want);
    }

    #[test]
    fn rates_are_per_thread_sorted_and_count_new_threads() {
        let a = sample(100, &[(1, "main", 50, 0), (2, "blocking-1", 100, 0)]);
        let b = sample(
            105,
            &[
                (1, "main", 50, 0),
                (2, "blocking-1", 120, 0),
                (3, "new", 5, 0),
            ],
        );
        let u = usage(&a, &b, TEN);
        assert_eq!(
            u.by_thread,
            [("blocking-1".to_owned(), 2.0), ("new".to_owned(), 0.5)]
        );
        assert_eq!(u.wakeups_per_sec, 2.5);
        assert_eq!(u.cpu_percent, 0.5);
        assert_eq!(u.threads, 3);
        assert!(u.over(BUDGET).is_empty());
    }

    #[test]
    fn moving_mouse_leaves_capture_out_of_the_budget() {
        let a = sample(
            0,
            &[(1, "toolbox-input", 0, 0), (2, "toolbox-input-w", 0, 0)],
        );
        let b = sample(
            80,
            &[
                (1, "toolbox-input", 1250, 70),
                (2, "toolbox-input-w", 40, 5),
            ],
        );
        let u = usage(&a, &b, TEN);
        assert_eq!(u.mouse_moving, Some(125.0));
        assert_eq!(u.wakeups_per_sec, 0.0);
        assert_eq!(u.cpu_percent, 0.5);
        assert!(u.over(BUDGET).is_empty());
        assert!(
            u.summary().contains("mouse em movimento"),
            "{}",
            u.summary()
        );
    }

    #[test]
    fn over_budget_names_the_number_and_the_busiest_thread() {
        let a = sample(0, &[(1, "toolbox-timer", 0, 0)]);
        let mut b = sample(30, &[(1, "toolbox-timer", 200, 30)]);
        b.rss_kib = 25 * 1024;
        let over = usage(&a, &b, TEN).over(BUDGET).join("; ");
        for part in ["26.0 MiB", "20.0/s", "toolbox-timer", "3.0% de CPU"] {
            assert!(over.contains(part), "{part} em {over}");
        }
    }
}
