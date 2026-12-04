//! `rescue` — lê arquivos de partições de disco **sem escrever nelas** e copia
//! para a pasta pessoal. FAT32 (com nomes longos, A3b), ext2/3/4 (A3c) e NTFS
//! (A3d).
//!
//! ```text
//! rescue ls  <disco> <partição> [caminho]
//! rescue cat <disco> <partição> <caminho>
//! rescue cp  <disco> <partição> <origem> <destino-na-pasta-pessoal>
//! ```
//! `<disco>`: número ou nome (`disks` mostra); `<partição>`: número da tabela,
//! ou `0` para o disco inteiro (sem tabela).

use sora_ext4::{Ext4, Kind, SectorReader};
use sora_fat32::{BlockDevice, Fat32, IoError};
use sora_ntfs::Ntfs;
use sora_parts::{Table, read_table};
use sora_sdk::storage::{self, DiskInfo};
use sora_sdk::{App, env, fs, print, println, process};

struct Rescue;

const SECTOR: usize = 512;

/// Setores lidos de uma vez (leitura antecipada): o FAT32 pede um setor por
/// vez, e cada pedido ao host custa caro.
const WINDOW: u64 = 64;

/// Uma partição vista como dispositivo de blocos **somente leitura**, com uma
/// janela de cache de `WINDOW` setores.
struct PartDev {
    disk: u32,
    start: u64,
    sectors: u64,
    cache_lba: u64,
    cache: Vec<u8>,
}

impl PartDev {
    fn new(disk: u32, start: u64, sectors: u64) -> Self {
        Self {
            disk,
            start,
            sectors,
            cache_lba: 0,
            cache: Vec::new(),
        }
    }

    /// Um setor (relativo à partição), da janela de cache.
    fn sector(&mut self, lba: u64) -> Result<&[u8], IoError> {
        let cached = (self.cache.len() / SECTOR) as u64;
        if lba < self.cache_lba || lba >= self.cache_lba + cached {
            let first = lba - lba % WINDOW;
            let n = WINDOW.min(self.sectors - first);
            self.cache =
                storage::read(self.disk, self.start + first, n as u32).map_err(|_| IoError)?;
            self.cache_lba = first;
        }
        let a = (lba - self.cache_lba) as usize * SECTOR;
        self.cache.get(a..a + SECTOR).ok_or(IoError)
    }
}

impl BlockDevice for PartDev {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), IoError> {
        let total = (buf.len() / SECTOR) as u64;
        if lba + total > self.sectors {
            return Err(IoError);
        }
        for k in 0..total {
            let a = k as usize * SECTOR;
            let s = self.sector(lba + k)?;
            buf[a..a + SECTOR].copy_from_slice(s);
        }
        Ok(())
    }

    /// Nunca escreve no disco de origem.
    fn write(&mut self, _: u64, _: &[u8]) -> Result<(), IoError> {
        Err(IoError)
    }

    fn sectors(&self) -> u64 {
        self.sectors
    }
}

impl sora_ntfs::SectorReader for PartDev {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), sora_ntfs::IoError> {
        BlockDevice::read(self, lba, buf).map_err(|_| sora_ntfs::IoError)
    }
}

impl SectorReader for PartDev {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), sora_ext4::IoError> {
        BlockDevice::read(self, lba, buf).map_err(|_| sora_ext4::IoError)
    }
}

/// Maior arquivo lido (o mesmo limite da pasta pessoal).
const MAX_FILE: u64 = 16 * 1024 * 1024;

/// Sistema de arquivos aberto (somente leitura).
enum Volume {
    Fat(Fat32<PartDev>),
    Ext(Ext4<PartDev>),
    Ntfs(Ntfs<PartDev>),
}

/// Entrada para `ls`.
struct Item {
    name: String,
    dir: bool,
    size: u64,
    /// Destino, se for link simbólico.
    link: Option<String>,
}

impl Volume {
    fn list(&mut self, path: &str) -> Result<Vec<Item>, String> {
        match self {
            Volume::Fat(fs) => Ok(fs
                .list(path)
                .map_err(|e| why(path, e))?
                .into_iter()
                .map(|e| Item {
                    name: e.long_name.unwrap_or(e.name),
                    dir: e.is_dir,
                    size: e.size as u64,
                    link: None,
                })
                .collect()),
            Volume::Ext(fs) => {
                let entries = fs.list(path).map_err(|e| why_ext(path, e))?;
                Ok(entries
                    .into_iter()
                    .map(|e| {
                        let full = format!("{}/{}", path.trim_end_matches('/'), e.name);
                        let link = (e.kind == Kind::Symlink)
                            .then(|| fs.read_link(&full).unwrap_or_default());
                        Item {
                            name: e.name,
                            dir: e.kind == Kind::Dir,
                            size: e.size,
                            link,
                        }
                    })
                    .collect())
            }
            Volume::Ntfs(fs) => Ok(fs
                .list(path)
                .map_err(|e| why_ntfs(path, e))?
                .into_iter()
                .map(|e| Item {
                    name: e.name,
                    dir: e.is_dir,
                    size: e.size,
                    link: None,
                })
                .collect()),
        }
    }

    fn read(&mut self, path: &str) -> Result<Vec<u8>, String> {
        match self {
            Volume::Fat(fs) => fs.read_file(path).map_err(|e| why(path, e)),
            Volume::Ext(fs) => fs.read_file(path, MAX_FILE).map_err(|e| why_ext(path, e)),
            Volume::Ntfs(fs) => fs.read_file(path, MAX_FILE).map_err(|e| why_ntfs(path, e)),
        }
    }
}

/// Mensagem legível para um erro do ext4.
fn why_ext(path: &str, e: sora_ext4::Error) -> String {
    use sora_ext4::Error as E;
    let what = match e {
        E::NotFound => "não existe",
        E::NotADirectory => "não é uma pasta",
        E::IsADirectory => "é uma pasta",
        E::TooLarge => "arquivo grande demais (máx. 16 MiB)",
        E::Io => "erro de leitura",
        E::NotExt => "não é ext",
        E::Corrupt(m) => m,
        E::Unsupported(m) => return format!("ext4 com recurso não suportado: {m}"),
    };
    format!("{path}: {what}")
}

/// Mensagem legível para um erro do NTFS.
fn why_ntfs(path: &str, e: sora_ntfs::Error) -> String {
    use sora_ntfs::Error as E;
    let what = match e {
        E::NotFound => "não existe",
        E::NotADirectory => "não é uma pasta",
        E::IsADirectory => "é uma pasta",
        E::TooLarge => "arquivo grande demais (máx. 16 MiB)",
        E::Io => "erro de leitura",
        E::NotNtfs => "não é NTFS",
        E::Corrupt(m) => m,
        E::Unsupported(m) => return format!("{path}: NTFS com recurso não suportado: {m}"),
    };
    format!("{path}: {what}")
}

fn usage() -> ! {
    println!("uso: rescue ls  <disco> <partição> [caminho]");
    println!("     rescue cat <disco> <partição> <caminho>");
    println!("     rescue cp  <disco> <partição> <origem> <destino>");
    process::exit(2)
}

fn fail(msg: &str) -> ! {
    println!("rescue: {msg}");
    process::exit(1)
}

fn find_disk(spec: &str) -> DiskInfo {
    let disks = storage::disks();
    if let Some(d) = disks
        .iter()
        .find(|d| d.name == spec || spec.parse::<u32>().ok() == Some(d.id))
    {
        return d.clone();
    }
    let known: Vec<String> = disks
        .iter()
        .map(|d| format!("{} ({})", d.name, d.id))
        .collect();
    if known.is_empty() {
        fail(&format!(
            "disco não encontrado: {spec} (nenhum disco visível)"
        ))
    } else {
        fail(&format!(
            "disco não encontrado: {spec}; discos: {}",
            known.join(", ")
        ))
    }
}

/// Partição `n` do disco (0 = disco inteiro).
fn partition(d: &DiskInfo, n: &str) -> PartDev {
    let n: u32 = n
        .parse()
        .unwrap_or_else(|_| fail(&format!("partição inválida: {n}")));
    if n == 0 {
        return PartDev::new(d.id, 0, d.sectors);
    }
    let table = read_table(d.sectors, |lba, c| storage::read(d.id, lba, c))
        .unwrap_or_else(|e| fail(&e.to_string()));
    let parts = match table {
        Table::Mbr(p) | Table::Gpt { partitions: p, .. } => p,
        Table::None => fail("o disco não tem tabela de partições (use 0)"),
    };
    let p = parts
        .into_iter()
        .find(|p| p.index == n)
        .unwrap_or_else(|| fail(&format!("partição {n} não existe")));
    PartDev::new(d.id, p.first_lba, p.sectors())
}

/// Abre FAT32 ou ext2/3/4, ou explica que sistema de arquivos é.
fn mount(dev: PartDev) -> Volume {
    let (disk, start, sectors) = (dev.disk, dev.start, dev.sectors);
    if let Ok(fs) = Fat32::mount(dev) {
        return Volume::Fat(fs);
    }
    match Ext4::mount(PartDev::new(disk, start, sectors)) {
        Ok(fs) => {
            if fs.needs_recovery() {
                println!("aviso: o journal do ext4 não foi aplicado; dados recentes podem faltar");
            }
            return Volume::Ext(fs);
        }
        Err(sora_ext4::Error::Unsupported(m)) => {
            fail(&format!("ext4 com recurso não suportado: {m}"))
        }
        Err(_) => {}
    }
    match Ntfs::mount(PartDev::new(disk, start, sectors)) {
        Ok(fs) => return Volume::Ntfs(fs),
        Err(sora_ntfs::Error::NotNtfs) => {}
        Err(e) => fail(&format!("NTFS ilegível: {e:?}")),
    }
    fail("sistema de arquivos desconhecido")
}

/// Mensagem legível para um erro do FAT32.
fn why(path: &str, e: sora_fat32::Error) -> String {
    use sora_fat32::Error as E;
    let what = match e {
        E::NotFound => "não existe",
        E::NotADirectory => "não é uma pasta",
        E::IsADirectory => "é uma pasta",
        E::Io => "erro de leitura",
        E::Corrupt(m) | E::Unsupported(m) => m,
        _ => "erro",
    };
    format!("{path}: {what}")
}

fn path_arg(args: &[String], i: usize) -> String {
    let p = args.get(i).map(String::as_str).unwrap_or("/");
    if p.starts_with('/') {
        p.to_string()
    } else {
        format!("/{p}")
    }
}

impl App for Rescue {
    fn run() -> Result<(), String> {
        let args = env::args();
        if args.len() < 4 {
            usage();
        }
        let disk = find_disk(&args[2]);
        let mut vol = mount(partition(&disk, &args[3]));
        match args[1].as_str() {
            "ls" => {
                let path = path_arg(&args, 4);
                let entries = vol.list(&path).unwrap_or_else(|e| fail(&e));
                for e in entries {
                    match (&e.link, e.dir) {
                        (Some(to), _) => println!("{} -> {to}", e.name),
                        (None, true) => println!("{}/", e.name),
                        (None, false) => println!("{:<32}{:>12}", e.name, e.size),
                    }
                }
            }
            "cat" => {
                if args.len() < 5 {
                    usage();
                }
                let path = path_arg(&args, 4);
                let data = vol.read(&path).unwrap_or_else(|e| fail(&e));
                print!("{}", String::from_utf8_lossy(&data));
            }
            "cp" => {
                if args.len() < 6 {
                    usage();
                }
                let path = path_arg(&args, 4);
                let data = vol.read(&path).unwrap_or_else(|e| fail(&e));
                fs::write(&args[5], &data).unwrap_or_else(|e| fail(&e));
                println!("copiado: {path} → {} ({} bytes)", args[5], data.len());
            }
            _ => usage(),
        }
        Ok(())
    }
}

sora_sdk::export_app!(Rescue);
