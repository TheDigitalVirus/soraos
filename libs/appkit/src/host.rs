//! O que os apps precisam do sistema. O app WASM implementa isto com o SDK; os testes, com
//! memória.

/// Entrada de diretório.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
}

/// Janela aberta (para o Monitor).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WinInfo {
    pub id: u32,
    pub app: String,
    pub title: String,
    pub focused: bool,
}

pub use sora_host_common::sysinfo::{ProcInfo, Stats, VEntry, Volume};

pub trait Host {
    /// Segundos Unix (UTC).
    fn wall_secs(&self) -> u64;
    /// Milissegundos desde um ponto fixo (monotônico).
    fn monotonic_ms(&self) -> u64;
    /// Fuso do usuário, em minutos a leste de UTC (Brasília: -180). Vem das Configurações.
    fn utc_offset_min(&self) -> i32 {
        0
    }
    /// Tema escuro (senão, claro). Vem das Configurações.
    fn dark(&self) -> bool {
        true
    }
    /// Altera uma preferência (`theme`, `layout`, `utc-offset`, `clock-24h`).
    fn set_pref(&mut self, _key: &str, _value: &str) -> Result<(), String> {
        Err("preferências indisponíveis".into())
    }
    /// Layout do teclado do sistema (`us`, `br-abnt2`).
    fn layout(&self) -> String {
        "us".into()
    }
    /// Relógio de 24 horas (senão, 12 h com AM/PM).
    fn clock_24h(&self) -> bool {
        true
    }
    /// Argumentos do app (sem o nome do programa).
    fn args(&self) -> Vec<String> {
        Vec::new()
    }
    /// Registra uma linha de log (os gates conferem o resultado dos apps por aqui).
    fn log(&self, _msg: &str) {}

    fn read(&self, _path: &str) -> Result<Vec<u8>, String> {
        Err("sem acesso a arquivos".into())
    }
    fn write(&mut self, _path: &str, _data: &[u8]) -> Result<(), String> {
        Err("sem acesso a arquivos".into())
    }
    fn list(&self, _path: &str) -> Result<Vec<DirEntry>, String> {
        Err("sem acesso a arquivos".into())
    }
    fn mkdir(&mut self, _path: &str) -> Result<(), String> {
        Err("sem acesso a arquivos".into())
    }
    fn remove(&mut self, _path: &str) -> Result<(), String> {
        Err("sem acesso a arquivos".into())
    }
    /// Janelas abertas (precisa da capability `wm`).
    /// Árvore do sistema (`/`, `/bin`, `/data/home`...). Somente leitura fora de `/data/home`.
    fn vfs_list(&self, _path: &str) -> Result<Vec<VEntry>, String> {
        Err("árvore do sistema indisponível".into())
    }
    fn vfs_volume(&self, _path: &str) -> Result<Volume, String> {
        Err("volumes indisponíveis".into())
    }
    fn vfs_rename(&mut self, _from: &str, _to: &str) -> Result<(), String> {
        Err("renomear indisponível".into())
    }
    fn sys_stats(&self) -> Stats {
        Stats::default()
    }
    fn sys_procs(&self) -> Vec<ProcInfo> {
        Vec::new()
    }
    fn windows(&self) -> Vec<WinInfo> {
        Vec::new()
    }
    /// Traz a janela `id` para a frente.
    fn focus(&mut self, _id: u32) -> Result<(), String> {
        Err("sem capability wm".into())
    }
    /// Pares (rótulo, valor) sobre o sistema: edição, versão da ABI…
    fn system(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    /// Nomes dos apps instalados.
    fn apps(&self) -> Vec<String> {
        Vec::new()
    }
    /// Inicia um app sem esperar.
    fn spawn(&mut self, _app: &str, _args: &[String]) -> Result<(), String> {
        Err("não é possível abrir apps".into())
    }

    /// Inicia `app` com a entrada, a saída e o erro padrão ligados a este host (um pseudoterminal
    /// sem os atributos de tty): só um por vez. Exige `proc` e `ipc`.
    fn pty_open(&mut self, _app: &str, _args: &[String]) -> Result<(), String> {
        Err("sem terminal de processos".into())
    }
    /// Escreve na entrada padrão do programa do pseudoterminal.
    fn pty_write(&mut self, _data: &[u8]) -> Result<(), String> {
        Err("sem terminal de processos".into())
    }
    /// Saída (padrão e erro, na ordem de chegada) ainda não lida; não espera.
    fn pty_read(&mut self) -> Vec<u8> {
        Vec::new()
    }
    /// O programa ainda pode produzir saída?
    fn pty_alive(&mut self) -> bool {
        false
    }
    /// Fecha a entrada padrão do programa (fim da entrada, como Ctrl+D).
    fn pty_close_input(&mut self) {}
}

/// Data civil (UTC) a partir de segundos Unix: (ano, mês, dia, hora, minuto, segundo, dia da
/// semana 0 = domingo). `civil_from_days`, H. Hinnant.
pub fn civil(secs: i64) -> (i64, u32, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    let wd = ((days % 7 + 11) % 7) as u32; // 1970-01-01 foi quinta (4)
    (y, m, d, (rem / 3600) as u32, (rem / 60 % 60) as u32, (rem % 60) as u32, wd)
}

#[cfg(test)]
mod tests {
    use super::civil;

    #[test]
    fn civil_dates() {
        assert_eq!(civil(0), (1970, 1, 1, 0, 0, 0, 4));
        // 2026-12-11 16:30:05 UTC, sexta-feira.
        assert_eq!(civil(1_797_006_605), (2026, 12, 11, 16, 30, 5, 5));
        assert_eq!(civil(-1), (1969, 12, 31, 23, 59, 59, 3));
    }
}
