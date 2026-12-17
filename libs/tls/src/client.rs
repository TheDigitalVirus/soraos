//! Cliente TLS sobre a API *unbuffered* do rustls: sem `std`, sem E/S própria.
//!
//! O chamador entrega um [`Transport`] bloqueante (no SORAOS, um socket TCP de `sora:app/net`) e
//! recebe um fluxo de bytes em claro. A validação do certificado (cadeia, nome, validade) é a do
//! `rustls-webpki`; o relógio vem de uma função `fn() -> u64` (segundos Unix).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;

use rustls::client::UnbufferedClientConnection;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::time_provider::TimeProvider;
use rustls::unbuffered::{ConnectionState, EncodeError, EncryptError, InsufficientSizeError, UnbufferedStatus};
use rustls::{ClientConfig, RootCertStore};

/// Maior volume de bytes do outro lado guardado antes de serem consumidos (um registro TLS tem
/// no máximo ~16,6 KiB).
const MAX_INCOMING: usize = 64 * 1024;
/// Pedaço de dados da aplicação por registro.
const CHUNK: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

fn tls(e: impl core::fmt::Display) -> Error {
    Error(format!("TLS: {e}"))
}

/// E/S bloqueante do outro lado da conexão (bytes cifrados).
pub trait Transport {
    fn send(&mut self, data: &[u8]) -> Result<(), String>;
    /// Próximos bytes (até `max`). Lista vazia = o outro lado fechou a conexão.
    fn recv(&mut self, max: usize) -> Result<Vec<u8>, String>;
}

#[derive(Debug)]
struct Clock(fn() -> u64);

impl TimeProvider for Clock {
    fn current_time(&self) -> Option<UnixTime> {
        Some(UnixTime::since_unix_epoch(Duration::from_secs((self.0)())))
    }
}

/// Configuração do cliente: raízes confiáveis e relógio. Reaproveitável entre conexões.
#[derive(Clone)]
pub struct Config {
    inner: Arc<ClientConfig>,
}

impl Config {
    /// `roots`: certificados de CA em DER. `now`: segundos Unix (a validade do certificado é
    /// conferida contra ele). Devolve erro se alguma raiz não for um certificado válido.
    pub fn new(roots: &[&[u8]], now: fn() -> u64) -> Result<Self, Error> {
        let mut store = RootCertStore::empty();
        for der in roots {
            store.add(CertificateDer::from(*der)).map_err(tls)?;
        }
        Self::with_store(store, now)
    }

    /// Raízes no formato `roots.bin` ([`crate::roots`]).
    pub fn from_roots_bin(data: &[u8], now: fn() -> u64) -> Result<Self, Error> {
        let roots = crate::roots::parse(data).ok_or_else(|| Error("TLS: roots.bin inválido".to_string()))?;
        Self::with_store(RootCertStore { roots }, now)
    }

    /// Como `new`, com um `RootCertStore` pronto (testes e raízes embutidas).
    pub fn with_store(store: RootCertStore, now: fn() -> u64) -> Result<Self, Error> {
        if store.is_empty() {
            return Err(Error("TLS: nenhuma raiz confiável (o HTTPS exige /etc/ssl/roots.bin)".to_string()));
        }
        let cfg = ClientConfig::builder_with_details(Arc::new(crate::provider()), Arc::new(Clock(now)))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(tls)?
            .with_root_certificates(store)
            .with_no_client_auth();
        Ok(Self { inner: Arc::new(cfg) })
    }
}

/// Conexão TLS estabelecida (handshake concluído).
pub struct Stream<T: Transport> {
    t: T,
    conn: UnbufferedClientConnection,
    /// Bytes cifrados recebidos ainda não consumidos.
    incoming: Vec<u8>,
    /// Bytes cifrados prontos para enviar.
    outgoing: Vec<u8>,
    /// Dados da aplicação já decifrados e ainda não lidos.
    plain: Vec<u8>,
    closed: bool,
}

enum Step {
    /// Handshake terminado ou nada a fazer: o chamador decide.
    Idle,
    /// Chegaram dados da aplicação (`plain`).
    Data,
    /// A conexão foi encerrada (`close_notify` ou fechamento limpo).
    Closed,
}

impl<T: Transport> Stream<T> {
    /// Conecta e faz o handshake com `host` (o nome é validado contra o certificado).
    pub fn connect(t: T, config: &Config, host: &str) -> Result<Self, Error> {
        let name = ServerName::try_from(host.to_string()).map_err(|_| Error(format!("TLS: nome inválido '{host}'")))?;
        let conn = UnbufferedClientConnection::new(config.inner.clone(), name).map_err(tls)?;
        let mut s = Self {
            t,
            conn,
            incoming: Vec::new(),
            outgoing: Vec::new(),
            plain: Vec::new(),
            closed: false,
        };
        loop {
            match s.step(None)? {
                Step::Idle => return Ok(s),
                Step::Data => {}
                Step::Closed => return Err(Error("TLS: conexão encerrada durante o handshake".to_string())),
            }
        }
    }

    /// Envia `data` (cifrado) por inteiro.
    pub fn write_all(&mut self, data: &[u8]) -> Result<(), Error> {
        for chunk in data.chunks(CHUNK) {
            match self.step(Some(chunk))? {
                Step::Closed => return Err(Error("TLS: conexão encerrada".to_string())),
                Step::Idle | Step::Data => {}
            }
        }
        self.flush()
    }

    /// Próximos dados em claro; vazio = o servidor encerrou (fim do fluxo).
    pub fn read(&mut self) -> Result<Vec<u8>, Error> {
        loop {
            if !self.plain.is_empty() {
                return Ok(core::mem::take(&mut self.plain));
            }
            if self.closed {
                return Ok(Vec::new());
            }
            match self.step(None)? {
                Step::Closed => {
                    self.closed = true;
                }
                Step::Data => {}
                Step::Idle => self.fill()?,
            }
        }
    }

    /// Envia `close_notify` (melhor esforço) e devolve o transporte.
    pub fn close(mut self) -> T {
        let _ = self.try_close();
        self.t
    }

    fn try_close(&mut self) -> Result<(), Error> {
        let status = self.conn.process_tls_records(&mut []);
        if let Ok(ConnectionState::WriteTraffic(mut w)) = status.state {
            let mut buf = vec![0u8; 64];
            let n = w.queue_close_notify(&mut buf).map_err(|_| Error("TLS: close_notify".to_string()))?;
            self.outgoing.extend_from_slice(&buf[..n]);
        }
        self.flush()
    }

    fn flush(&mut self) -> Result<(), Error> {
        if !self.outgoing.is_empty() {
            let out = core::mem::take(&mut self.outgoing);
            self.t.send(&out).map_err(Error)?;
        }
        Ok(())
    }

    /// Lê do transporte e guarda em `incoming`.
    fn fill(&mut self) -> Result<(), Error> {
        self.flush()?;
        let more = self.t.recv(MAX_INCOMING - self.incoming.len().min(MAX_INCOMING - 1)).map_err(Error)?;
        if more.is_empty() {
            // Fim do TCP sem `close_notify`: tratado como fim do fluxo só depois do handshake.
            if self.conn_is_up() {
                self.closed = true;
                return Ok(());
            }
            return Err(Error("TLS: o servidor fechou a conexão no meio do handshake".to_string()));
        }
        if self.incoming.len() + more.len() > MAX_INCOMING {
            return Err(Error("TLS: registro grande demais".to_string()));
        }
        self.incoming.extend_from_slice(&more);
        Ok(())
    }

    fn conn_is_up(&self) -> bool {
        !self.conn.is_handshaking()
    }

    /// Avança a máquina de estados do rustls. Com `app = Some(..)` cifra esses dados quando a
    /// conexão está pronta para escrita.
    fn step(&mut self, mut app: Option<&[u8]>) -> Result<Step, Error> {
        loop {
            let UnbufferedStatus { mut discard, state } = self.conn.process_tls_records(&mut self.incoming);
            let state = state.map_err(tls)?;
            let result = match state {
                ConnectionState::EncodeTlsData(mut st) => {
                    encode(&mut self.outgoing, |buf| st.encode(buf))?;
                    None
                }
                ConnectionState::TransmitTlsData(st) => {
                    st.done();
                    let out = core::mem::take(&mut self.outgoing);
                    self.t.send(&out).map_err(Error)?;
                    None
                }
                ConnectionState::BlockedHandshake => {
                    // Falta dado do servidor: sai do empréstimo de `incoming` antes de ler mais.
                    Some(Step::Idle)
                }
                ConnectionState::WriteTraffic(mut st) => {
                    if let Some(data) = app.take() {
                        encrypt(&mut self.outgoing, data, |d, buf| st.encrypt(d, buf))?;
                        None
                    } else {
                        Some(Step::Idle)
                    }
                }
                ConnectionState::ReadTraffic(mut st) => {
                    while let Some(rec) = st.next_record() {
                        let rec = rec.map_err(tls)?;
                        discard += rec.discard;
                        self.plain.extend_from_slice(rec.payload);
                    }
                    Some(Step::Data)
                }
                ConnectionState::PeerClosed | ConnectionState::Closed => Some(Step::Closed),
                _ => return Err(Error("TLS: estado inesperado do rustls".to_string())),
            };
            self.incoming.drain(..discard);
            match result {
                None => {}
                Some(Step::Idle) => {
                    // `Idle` com dados pendentes para enviar ou handshake incompleto: o chamador
                    // decide se precisa ler (BlockedHandshake) ou se terminou (WriteTraffic).
                    if self.conn.is_handshaking() {
                        self.fill()?;
                        continue;
                    }
                    self.flush()?;
                    return Ok(Step::Idle);
                }
                Some(other) => {
                    self.flush()?;
                    return Ok(other);
                }
            }
        }
    }
}

/// Chama `f` com o fim livre de `out`, aumentando o buffer até caber.
fn encode(out: &mut Vec<u8>, mut f: impl FnMut(&mut [u8]) -> Result<usize, EncodeError>) -> Result<(), Error> {
    let mut size = 1024;
    loop {
        let start = out.len();
        out.resize(start + size, 0);
        match f(&mut out[start..]) {
            Ok(n) => {
                out.truncate(start + n);
                return Ok(());
            }
            Err(EncodeError::InsufficientSize(InsufficientSizeError { required_size })) => {
                out.truncate(start);
                size = required_size;
            }
            Err(e) => return Err(tls(e)),
        }
    }
}

fn encrypt(
    out: &mut Vec<u8>,
    data: &[u8],
    mut f: impl FnMut(&[u8], &mut [u8]) -> Result<usize, EncryptError>,
) -> Result<(), Error> {
    let mut size = data.len() + 64;
    loop {
        let start = out.len();
        out.resize(start + size, 0);
        match f(data, &mut out[start..]) {
            Ok(n) => {
                out.truncate(start + n);
                return Ok(());
            }
            Err(EncryptError::InsufficientSize(InsufficientSizeError { required_size })) => {
                out.truncate(start);
                size = required_size;
            }
            Err(e) => return Err(tls(e)),
        }
    }
}
