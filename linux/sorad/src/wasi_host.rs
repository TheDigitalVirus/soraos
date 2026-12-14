//! Subconjunto WASI 0.2 da ABI (A1c, ADR-010) na Linux Edition.
//!
//! Implementado à mão (sem `wasmtime-wasi`) para expor **exatamente** o mesmo
//! subconjunto que o Core: argumentos/ambiente, `exit`, relógios e aleatório.
//! Pollables existem no WIT (por causa de `monotonic-clock.subscribe-*`), mas
//! o host recusa criá-los — igual ao Core.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use sora_host_common::Capability;
use sora_host_common::stdio::{self, Read};
use sora_host_common::wasi::MAX_RANDOM;
use wasmtime::component::Resource;

use crate::AppState;
use crate::sora::app::term::Host as _;
use crate::wasi::cli::{environment, exit, stderr, stdin, stdout};
use crate::wasi::clocks::{monotonic_clock, wall_clock};
use crate::wasi::filesystem::{preopens, types as fst};
use crate::wasi::io::{error, poll, streams};
use sora_host_common::wasifs;
use crate::wasi::random::random;

/// Tipo do resource `wasi:io/poll.pollable`. Nunca é criado por este host.
pub struct Pollable;

/// Trap usado para encerrar o app por `wasi:cli/exit` (código; 0 = sucesso).
#[derive(Debug)]
pub struct AppExit(pub u8);

impl std::fmt::Display for AppExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "exit({})", self.0)
    }
}

impl std::error::Error for AppExit {}

/// Origem do relógio monotônico (o WASI não fixa a origem).
pub(crate) fn epoch() -> Instant {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

fn no_pollables<T>() -> wasmtime::Result<T> {
    wasmtime::bail!("pollables não são suportados pela ABI do SORAOS (ADR-010)")
}

impl environment::Host for AppState {
    fn get_environment(&mut self) -> wasmtime::Result<Vec<(String, String)>> {
        Ok(self.env.clone())
    }
    fn get_arguments(&mut self) -> wasmtime::Result<Vec<String>> {
        Ok(self.args.clone())
    }
    fn initial_cwd(&mut self) -> wasmtime::Result<Option<String>> {
        Ok(None)
    }
}

impl exit::Host for AppState {
    fn exit(&mut self, status: Result<(), ()>) -> wasmtime::Result<()> {
        Err(wasmtime::Error::new(AppExit(u8::from(status.is_err()))))
    }
    fn exit_with_code(&mut self, code: u8) -> wasmtime::Result<()> {
        Err(wasmtime::Error::new(AppExit(code)))
    }
}

impl monotonic_clock::Host for AppState {
    fn now(&mut self) -> wasmtime::Result<monotonic_clock::Instant> {
        Ok(epoch().elapsed().as_nanos() as u64)
    }
    fn resolution(&mut self) -> wasmtime::Result<monotonic_clock::Duration> {
        Ok(1)
    }
    fn subscribe_instant(
        &mut self,
        _when: monotonic_clock::Instant,
    ) -> wasmtime::Result<Resource<Pollable>> {
        no_pollables()
    }
    fn subscribe_duration(
        &mut self,
        _when: monotonic_clock::Duration,
    ) -> wasmtime::Result<Resource<Pollable>> {
        no_pollables()
    }
}

impl wall_clock::Host for AppState {
    fn now(&mut self) -> wasmtime::Result<wall_clock::Datetime> {
        let d = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Ok(wall_clock::Datetime {
            seconds: d.as_secs(),
            nanoseconds: d.subsec_nanos(),
        })
    }
    fn resolution(&mut self) -> wasmtime::Result<wall_clock::Datetime> {
        Ok(wall_clock::Datetime {
            seconds: 0,
            nanoseconds: 1,
        })
    }
}

impl random::Host for AppState {
    fn get_random_bytes(&mut self, len: u64) -> wasmtime::Result<Vec<u8>> {
        if len > MAX_RANDOM {
            wasmtime::bail!("get-random-bytes: {len} bytes é demais");
        }
        let mut buf = vec![0u8; len as usize];
        getrandom::getrandom(&mut buf).map_err(|e| wasmtime::format_err!("getrandom: {e}"))?;
        Ok(buf)
    }
    fn get_random_u64(&mut self) -> wasmtime::Result<u64> {
        let mut b = [0u8; 8];
        getrandom::getrandom(&mut b).map_err(|e| wasmtime::format_err!("getrandom: {e}"))?;
        Ok(u64::from_le_bytes(b))
    }
}

impl poll::Host for AppState {
    fn poll(&mut self, _in: Vec<Resource<Pollable>>) -> wasmtime::Result<Vec<u32>> {
        no_pollables()
    }
}

impl poll::HostPollable for AppState {
    fn ready(&mut self, _p: Resource<Pollable>) -> wasmtime::Result<bool> {
        no_pollables()
    }
    fn block(&mut self, _p: Resource<Pollable>) -> wasmtime::Result<()> {
        no_pollables()
    }
    fn drop(&mut self, _rep: Resource<Pollable>) -> wasmtime::Result<()> {
        Ok(())
    }
}

/// Tipos dos resources `wasi:io/streams` e `wasi:io/error` (U0, ADR-028). O número do handle (`rep`) é o fixo de
/// `sora_host_common::stdio`; o `error` nunca é criado.
pub struct InputStream;
/// Tipos dos resources `wasi:filesystem/types` (U0d): o número é o do `Files` do app.
pub struct Descriptor;
pub struct DirStream;

/// Destino de um `output-stream`: fluxo padrão ou arquivo.
pub enum Out {
    Std(u8),
    File(u32),
}
pub struct OutputStream;
pub struct IoError;

fn unsupported<T>() -> wasmtime::Result<T> {
    wasmtime::bail!("{}", stdio::UNSUPPORTED)
}

impl AppState {
    fn out_fd(&mut self, r: &Resource<OutputStream>) -> wasmtime::Result<Out> {
        if self.wasi_files.is_out(r.rep()) {
            self.require(Capability::Fs, "wasi:io/streams")?;
            return Ok(Out::File(r.rep()));
        }
        self.require(Capability::Term, "wasi:io/streams")?;
        match r.rep() {
            stdio::STDOUT => Ok(Out::Std(1)),
            stdio::STDERR => Ok(Out::Std(2)),
            _ => wasmtime::bail!("handle de output-stream inválido"),
        }
    }

    /// `Ok(false)` = o fluxo de arquivo falhou (`stream-error::closed`).
    fn put_out(&mut self, out: &Out, data: &[u8]) -> wasmtime::Result<bool> {
        match out {
            Out::Std(fd) => self.write_out(*fd, data).map(|()| true),
            Out::File(sid) => {
                let (files, fs) = (&mut self.wasi_files, &mut self.fs);
                Ok(files.stream_write(fs, *sid, data).is_ok())
            }
        }
    }

    fn write_out(&mut self, fd: u8, data: &[u8]) -> wasmtime::Result<()> {
        let pid = self.pid;
        let end = self.ctx.ipc.lock().unwrap_or_else(|e| e.into_inner()).stdio_end(pid, fd as usize);
        let Some(end) = end else {
            // Sem ligação, erro e saída vão ao terminal.
            return self.write(String::from_utf8_lossy(data).into_owned());
        };
        for chunk in data.chunks(sora_host_common::ipc::MAX_MSG) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                let r = self.ctx.ipc.lock().unwrap_or_else(|e| e.into_inner()).send(pid, end, chunk);
                match r {
                    // Fila cheia: espera o leitor esvaziar (contrapressão do pipe).
                    Err(e) if e == sora_host_common::ipc::queue_full() && std::time::Instant::now() < deadline => {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    // Leitor fechado ou fila travada: o resto é descartado.
                    Err(_) => return Ok(()),
                    Ok(()) => break,
                }
            }
        }
        Ok(())
    }

    fn read_in(
        &mut self,
        r: &Resource<InputStream>,
        len: u64,
        block: bool,
    ) -> wasmtime::Result<Result<Vec<u8>, streams::StreamError>> {
        if self.wasi_files.is_in(r.rep()) {
            self.require(Capability::Fs, "wasi:io/streams")?;
            let (files, fs) = (&mut self.wasi_files, &mut self.fs);
            return Ok(files
                .stream_read(fs, r.rep(), len.min(stdio::MAX_READ))
                .map_err(|_| streams::StreamError::Closed));
        }
        self.require(Capability::Term, "wasi:io/streams")?;
        if r.rep() != stdio::STDIN {
            wasmtime::bail!("handle de input-stream inválido");
        }
        if !self.stdin.has_data() && !self.stdin.at_eof() {
            let pid = self.pid;
            let end = self.ctx.ipc.lock().unwrap_or_else(|e| e.into_inner()).stdio_end(pid, 0);
            if let Some(end) = end {
                loop {
                    let r = self.ctx.ipc.lock().unwrap_or_else(|e| e.into_inner()).try_recv(pid, end);
                    match r {
                        Ok(Some(b)) => self.stdin.feed(&b, false),
                        Ok(None) if block => {
                            std::thread::sleep(std::time::Duration::from_millis(1));
                            continue;
                        }
                        Ok(None) => {}
                        Err(_) => self.stdin.feed(&[], true),
                    }
                    break;
                }
            } else if block {
                let line = self.read_line()?;
                self.stdin.feed_line(line);
            }
        }
        Ok(match self.stdin.take(len) {
            Read::Data(d) => Ok(d),
            Read::Closed => Err(streams::StreamError::Closed),
        })
    }
}

impl stdin::Host for AppState {
    fn get_stdin(&mut self) -> wasmtime::Result<Resource<InputStream>> {
        self.require(Capability::Term, "wasi:cli/stdin")?;
        Ok(Resource::new_own(stdio::STDIN))
    }
}

impl stdout::Host for AppState {
    fn get_stdout(&mut self) -> wasmtime::Result<Resource<OutputStream>> {
        self.require(Capability::Term, "wasi:cli/stdout")?;
        Ok(Resource::new_own(stdio::STDOUT))
    }
}

impl stderr::Host for AppState {
    fn get_stderr(&mut self) -> wasmtime::Result<Resource<OutputStream>> {
        self.require(Capability::Term, "wasi:cli/stderr")?;
        Ok(Resource::new_own(stdio::STDERR))
    }
}

impl error::Host for AppState {}

impl error::HostError for AppState {
    fn to_debug_string(&mut self, _e: Resource<IoError>) -> wasmtime::Result<String> {
        unsupported()
    }
    fn drop(&mut self, _rep: Resource<IoError>) -> wasmtime::Result<()> {
        Ok(())
    }
}

impl streams::Host for AppState {}

impl streams::HostInputStream for AppState {
    fn read(&mut self, s: Resource<InputStream>, len: u64) -> wasmtime::Result<Result<Vec<u8>, streams::StreamError>> {
        self.read_in(&s, len, false)
    }
    fn blocking_read(
        &mut self,
        s: Resource<InputStream>,
        len: u64,
    ) -> wasmtime::Result<Result<Vec<u8>, streams::StreamError>> {
        self.read_in(&s, len, true)
    }
    fn skip(&mut self, _s: Resource<InputStream>, _len: u64) -> wasmtime::Result<Result<u64, streams::StreamError>> {
        unsupported()
    }
    fn blocking_skip(
        &mut self,
        _s: Resource<InputStream>,
        _len: u64,
    ) -> wasmtime::Result<Result<u64, streams::StreamError>> {
        unsupported()
    }
    fn subscribe(&mut self, _s: Resource<InputStream>) -> wasmtime::Result<Resource<Pollable>> {
        no_pollables()
    }
    fn drop(&mut self, rep: Resource<InputStream>) -> wasmtime::Result<()> {
        self.wasi_files.drop_resource(rep.rep());
        Ok(())
    }
}

impl streams::HostOutputStream for AppState {
    fn check_write(&mut self, s: Resource<OutputStream>) -> wasmtime::Result<Result<u64, streams::StreamError>> {
        self.out_fd(&s)?;
        Ok(Ok(stdio::MAX_WRITE))
    }
    fn write(
        &mut self,
        s: Resource<OutputStream>,
        contents: Vec<u8>,
    ) -> wasmtime::Result<Result<(), streams::StreamError>> {
        let out = self.out_fd(&s)?;
        if contents.len() as u64 > stdio::MAX_WRITE {
            wasmtime::bail!("write acima do que check-write autorizou");
        }
        Ok(if self.put_out(&out, &contents)? { Ok(()) } else { Err(streams::StreamError::Closed) })
    }
    fn blocking_write_and_flush(
        &mut self,
        s: Resource<OutputStream>,
        contents: Vec<u8>,
    ) -> wasmtime::Result<Result<(), streams::StreamError>> {
        let out = self.out_fd(&s)?;
        if contents.len() > stdio::MAX_BLOCKING_WRITE {
            wasmtime::bail!("dados grandes demais");
        }
        Ok(if self.put_out(&out, &contents)? { Ok(()) } else { Err(streams::StreamError::Closed) })
    }
    fn flush(&mut self, s: Resource<OutputStream>) -> wasmtime::Result<Result<(), streams::StreamError>> {
        self.out_fd(&s)?;
        Ok(Ok(()))
    }
    fn blocking_flush(&mut self, s: Resource<OutputStream>) -> wasmtime::Result<Result<(), streams::StreamError>> {
        self.out_fd(&s)?;
        Ok(Ok(()))
    }
    fn subscribe(&mut self, _s: Resource<OutputStream>) -> wasmtime::Result<Resource<Pollable>> {
        no_pollables()
    }
    fn write_zeroes(
        &mut self,
        _s: Resource<OutputStream>,
        _len: u64,
    ) -> wasmtime::Result<Result<(), streams::StreamError>> {
        unsupported()
    }
    fn blocking_write_zeroes_and_flush(
        &mut self,
        _s: Resource<OutputStream>,
        _len: u64,
    ) -> wasmtime::Result<Result<(), streams::StreamError>> {
        unsupported()
    }
    fn splice(
        &mut self,
        _s: Resource<OutputStream>,
        _src: Resource<InputStream>,
        _len: u64,
    ) -> wasmtime::Result<Result<u64, streams::StreamError>> {
        unsupported()
    }
    fn blocking_splice(
        &mut self,
        _s: Resource<OutputStream>,
        _src: Resource<InputStream>,
        _len: u64,
    ) -> wasmtime::Result<Result<u64, streams::StreamError>> {
        unsupported()
    }
    fn drop(&mut self, rep: Resource<OutputStream>) -> wasmtime::Result<()> {
        self.wasi_files.drop_resource(rep.rep());
        Ok(())
    }
}

// --- `wasi:filesystem` (U0d, ADR-028) --------------------------------------------------------

type FsRes<T> = wasmtime::Result<Result<T, fst::ErrorCode>>;

fn ec(code: u8) -> fst::ErrorCode {
    use fst::ErrorCode as E;
    match code {
        wasifs::ACCESS => E::Access,
        wasifs::BAD_DESCRIPTOR => E::BadDescriptor,
        wasifs::EXIST => E::Exist,
        wasifs::FILE_TOO_LARGE => E::FileTooLarge,
        wasifs::INVALID => E::Invalid,
        wasifs::IS_DIRECTORY => E::IsDirectory,
        wasifs::NAME_TOO_LONG => E::NameTooLong,
        wasifs::NO_ENTRY => E::NoEntry,
        wasifs::INSUFFICIENT_SPACE => E::InsufficientSpace,
        wasifs::NOT_DIRECTORY => E::NotDirectory,
        wasifs::NOT_EMPTY => E::NotEmpty,
        wasifs::UNSUPPORTED => E::Unsupported,
        wasifs::NOT_PERMITTED => E::NotPermitted,
        _ => E::Io,
    }
}

fn dtype(kind: u8) -> fst::DescriptorType {
    if kind == wasifs::TYPE_DIRECTORY {
        fst::DescriptorType::Directory
    } else {
        fst::DescriptorType::RegularFile
    }
}

fn stat_of(st: wasifs::Stat) -> fst::DescriptorStat {
    fst::DescriptorStat {
        type_: dtype(st.kind),
        link_count: 1,
        size: st.size,
        data_access_timestamp: None,
        data_modification_timestamp: (st.mtime > 0).then_some(wall_clock::Datetime { seconds: st.mtime, nanoseconds: 0 }),
        status_change_timestamp: None,
    }
}

impl AppState {
    fn need_fs(&mut self) -> wasmtime::Result<()> {
        self.require(Capability::Fs, "wasi:filesystem")
    }
}

impl fst::Host for AppState {
    fn filesystem_error_code(&mut self, _e: Resource<IoError>) -> wasmtime::Result<Option<fst::ErrorCode>> {
        Ok(None)
    }
}

impl preopens::Host for AppState {
    fn get_directories(&mut self) -> wasmtime::Result<Vec<(Resource<Descriptor>, String)>> {
        self.need_fs()?;
        Ok(vec![(Resource::new_own(wasifs::ROOT), wasifs::ROOT_NAME.to_string())])
    }
}

impl fst::HostDirectoryEntryStream for AppState {
    fn read_directory_entry(&mut self, s: Resource<DirStream>) -> FsRes<Option<fst::DirectoryEntry>> {
        self.need_fs()?;
        Ok(self
            .wasi_files
            .next_entry(s.rep())
            .map(|e| e.map(|(kind, name)| fst::DirectoryEntry { type_: dtype(kind), name }))
            .map_err(ec))
    }
    fn drop(&mut self, rep: Resource<DirStream>) -> wasmtime::Result<()> {
        self.wasi_files.drop_resource(rep.rep());
        Ok(())
    }
}

impl fst::HostDescriptor for AppState {
    fn read_via_stream(&mut self, d: Resource<Descriptor>, offset: u64) -> FsRes<Resource<InputStream>> {
        self.need_fs()?;
        Ok(self.wasi_files.read_via_stream(d.rep(), offset).map(Resource::new_own).map_err(ec))
    }
    fn write_via_stream(&mut self, d: Resource<Descriptor>, offset: u64) -> FsRes<Resource<OutputStream>> {
        self.need_fs()?;
        Ok(self.wasi_files.write_via_stream(d.rep(), Some(offset)).map(Resource::new_own).map_err(ec))
    }
    fn append_via_stream(&mut self, d: Resource<Descriptor>) -> FsRes<Resource<OutputStream>> {
        self.need_fs()?;
        Ok(self.wasi_files.write_via_stream(d.rep(), None).map(Resource::new_own).map_err(ec))
    }
    fn advise(&mut self, d: Resource<Descriptor>, _o: u64, _l: u64, _a: fst::Advice) -> FsRes<()> {
        self.need_fs()?;
        Ok(self.wasi_files.get_type(d.rep()).map(|_| ()).map_err(ec))
    }
    fn sync_data(&mut self, d: Resource<Descriptor>) -> FsRes<()> {
        self.need_fs()?;
        Ok(self.wasi_files.get_type(d.rep()).map(|_| ()).map_err(ec))
    }
    fn get_flags(&mut self, d: Resource<Descriptor>) -> FsRes<fst::DescriptorFlags> {
        self.need_fs()?;
        Ok(self.wasi_files.get_flags(d.rep()).map_err(ec).map(|f| {
            let mut flags = fst::DescriptorFlags::empty();
            if f & wasifs::FLAG_READ != 0 {
                flags |= fst::DescriptorFlags::READ;
            }
            if f & wasifs::FLAG_WRITE != 0 {
                flags |= fst::DescriptorFlags::WRITE;
            }
            flags
        }))
    }
    fn get_type(&mut self, d: Resource<Descriptor>) -> FsRes<fst::DescriptorType> {
        self.need_fs()?;
        Ok(self.wasi_files.get_type(d.rep()).map(dtype).map_err(ec))
    }
    fn set_size(&mut self, d: Resource<Descriptor>, size: u64) -> FsRes<()> {
        self.need_fs()?;
        let (files, fs) = (&mut self.wasi_files, &mut self.fs);
        Ok(files.set_size(fs, d.rep(), size).map_err(ec))
    }
    fn set_times(
        &mut self,
        _d: Resource<Descriptor>,
        _a: fst::NewTimestamp,
        _m: fst::NewTimestamp,
    ) -> FsRes<()> {
        self.need_fs()?;
        Ok(Err(fst::ErrorCode::Unsupported))
    }
    fn read(&mut self, d: Resource<Descriptor>, len: u64, offset: u64) -> FsRes<(Vec<u8>, bool)> {
        self.need_fs()?;
        let (files, fs) = (&mut self.wasi_files, &mut self.fs);
        Ok(files.read(fs, d.rep(), len.min(sora_host_common::fs::MAX_FILE as u64), offset).map_err(ec))
    }
    fn write(&mut self, d: Resource<Descriptor>, buf: Vec<u8>, offset: u64) -> FsRes<u64> {
        self.need_fs()?;
        let (files, fs) = (&mut self.wasi_files, &mut self.fs);
        Ok(files.write(fs, d.rep(), &buf, offset).map_err(ec))
    }
    fn read_directory(&mut self, d: Resource<Descriptor>) -> FsRes<Resource<DirStream>> {
        self.need_fs()?;
        let (files, fs) = (&mut self.wasi_files, &mut self.fs);
        Ok(files.read_directory(fs, d.rep()).map(Resource::new_own).map_err(ec))
    }
    fn sync(&mut self, d: Resource<Descriptor>) -> FsRes<()> {
        self.need_fs()?;
        Ok(self.wasi_files.get_type(d.rep()).map(|_| ()).map_err(ec))
    }
    fn create_directory_at(&mut self, d: Resource<Descriptor>, path: String) -> FsRes<()> {
        self.need_fs()?;
        let (files, fs) = (&mut self.wasi_files, &mut self.fs);
        Ok(files.create_directory_at(fs, d.rep(), &path).map_err(ec))
    }
    fn stat(&mut self, d: Resource<Descriptor>) -> FsRes<fst::DescriptorStat> {
        self.need_fs()?;
        let (files, fs) = (&mut self.wasi_files, &mut self.fs);
        Ok(files.stat(fs, d.rep()).map(stat_of).map_err(ec))
    }
    fn stat_at(&mut self, d: Resource<Descriptor>, _f: fst::PathFlags, path: String) -> FsRes<fst::DescriptorStat> {
        self.need_fs()?;
        let (files, fs) = (&mut self.wasi_files, &mut self.fs);
        Ok(files.stat_at(fs, d.rep(), &path).map(stat_of).map_err(ec))
    }
    fn set_times_at(
        &mut self,
        _d: Resource<Descriptor>,
        _f: fst::PathFlags,
        _p: String,
        _a: fst::NewTimestamp,
        _m: fst::NewTimestamp,
    ) -> FsRes<()> {
        self.need_fs()?;
        Ok(Err(fst::ErrorCode::Unsupported))
    }
    fn link_at(
        &mut self,
        _d: Resource<Descriptor>,
        _f: fst::PathFlags,
        _p: String,
        _n: Resource<Descriptor>,
        _np: String,
    ) -> FsRes<()> {
        self.need_fs()?;
        Ok(Err(fst::ErrorCode::Unsupported))
    }
    fn open_at(
        &mut self,
        d: Resource<Descriptor>,
        _pf: fst::PathFlags,
        path: String,
        of: fst::OpenFlags,
        df: fst::DescriptorFlags,
    ) -> FsRes<Resource<Descriptor>> {
        self.need_fs()?;
        let mut o = 0;
        for (flag, bit) in [
            (fst::OpenFlags::CREATE, wasifs::O_CREATE),
            (fst::OpenFlags::DIRECTORY, wasifs::O_DIRECTORY),
            (fst::OpenFlags::EXCLUSIVE, wasifs::O_EXCLUSIVE),
            (fst::OpenFlags::TRUNCATE, wasifs::O_TRUNCATE),
        ] {
            if of.contains(flag) {
                o |= bit;
            }
        }
        let mut f = 0;
        if df.contains(fst::DescriptorFlags::READ) {
            f |= wasifs::FLAG_READ;
        }
        if df.contains(fst::DescriptorFlags::WRITE) {
            f |= wasifs::FLAG_WRITE;
        }
        let (files, fs) = (&mut self.wasi_files, &mut self.fs);
        Ok(files.open_at(fs, d.rep(), &path, o, f).map(Resource::new_own).map_err(ec))
    }
    fn readlink_at(&mut self, _d: Resource<Descriptor>, _p: String) -> FsRes<String> {
        self.need_fs()?;
        Ok(Err(fst::ErrorCode::Unsupported))
    }
    fn remove_directory_at(&mut self, d: Resource<Descriptor>, path: String) -> FsRes<()> {
        self.need_fs()?;
        let (files, fs) = (&mut self.wasi_files, &mut self.fs);
        Ok(files.remove_directory_at(fs, d.rep(), &path).map_err(ec))
    }
    fn rename_at(
        &mut self,
        d: Resource<Descriptor>,
        old: String,
        n: Resource<Descriptor>,
        new: String,
    ) -> FsRes<()> {
        self.need_fs()?;
        let (files, fs) = (&mut self.wasi_files, &mut self.fs);
        Ok(files.rename_at(fs, d.rep(), &old, n.rep(), &new).map_err(ec))
    }
    fn symlink_at(&mut self, _d: Resource<Descriptor>, _o: String, _n: String) -> FsRes<()> {
        self.need_fs()?;
        Ok(Err(fst::ErrorCode::Unsupported))
    }
    fn unlink_file_at(&mut self, d: Resource<Descriptor>, path: String) -> FsRes<()> {
        self.need_fs()?;
        let (files, fs) = (&mut self.wasi_files, &mut self.fs);
        Ok(files.unlink_file_at(fs, d.rep(), &path).map_err(ec))
    }
    fn is_same_object(&mut self, a: Resource<Descriptor>, b: Resource<Descriptor>) -> wasmtime::Result<bool> {
        self.need_fs()?;
        Ok(self.wasi_files.same(a.rep(), b.rep()))
    }
    fn metadata_hash(&mut self, _d: Resource<Descriptor>) -> FsRes<fst::MetadataHashValue> {
        self.need_fs()?;
        Ok(Err(fst::ErrorCode::Unsupported))
    }
    fn metadata_hash_at(
        &mut self,
        _d: Resource<Descriptor>,
        _f: fst::PathFlags,
        _p: String,
    ) -> FsRes<fst::MetadataHashValue> {
        self.need_fs()?;
        Ok(Err(fst::ErrorCode::Unsupported))
    }
    fn drop(&mut self, rep: Resource<Descriptor>) -> wasmtime::Result<()> {
        self.wasi_files.drop_resource(rep.rep());
        Ok(())
    }
}
