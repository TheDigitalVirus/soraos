//! Named services: `register` a name and accept connections, or `connect` to a name.
//!
//! ```ignore
//! // server
//! let l = service::register("compositor")?;
//! loop { let (ch, client_pid) = l.accept()?; /* serve ch */ }
//! // client
//! let ch = service::connect("compositor")?;
//! ```

use alloc::vec::Vec;

use sora_abi::signals;

use crate::channel::Channel;
use crate::error::{Error, Result};
use crate::handle::{AsHandle, Handle};
use crate::sys;
use crate::time::Instant;

/// Who connected, as the kernel says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peer {
    pub pid: u64,
    pub uid: u16,
    pub gid: u16,
    pub session: u32,
}

/// A registered service name; closing it unregisters the name.
#[derive(Debug)]
pub struct Listener(Channel);

pub fn register(name: &str) -> Result<Listener> {
    let h = sys::service_register(name)?;
    // SAFETY: fresh handle owned by us.
    Ok(Listener(Channel::from_handle(unsafe {
        Handle::from_raw(h)
    })))
}

pub fn connect(name: &str) -> Result<Channel> {
    let h = sys::service_connect(name)?;
    // SAFETY: fresh handle owned by us.
    Ok(Channel::from_handle(unsafe { Handle::from_raw(h) }))
}

impl Listener {
    /// Next pending connection without blocking: `(channel, client pid)`.
    pub fn try_accept(&self) -> Result<(Channel, u64)> {
        self.try_accept_peer().map(|(c, p)| (c, p.pid))
    }

    /// [`Listener::try_accept`] with the client's user and session.
    pub fn try_accept_peer(&self) -> Result<(Channel, Peer)> {
        let mut buf = Vec::new();
        let mut hs = Vec::new();
        self.0.read(&mut buf, &mut hs)?;
        let b: [u8; 16] = buf
            .get(..16)
            .and_then(|b| b.try_into().ok())
            .ok_or(Error::BAD_STATE)?;
        let [
            p0,
            p1,
            p2,
            p3,
            p4,
            p5,
            p6,
            p7,
            u0,
            u1,
            g0,
            g1,
            s0,
            s1,
            s2,
            s3,
        ] = b;
        let peer = Peer {
            pid: u64::from_le_bytes([p0, p1, p2, p3, p4, p5, p6, p7]),
            uid: u16::from_le_bytes([u0, u1]),
            gid: u16::from_le_bytes([g0, g1]),
            session: u32::from_le_bytes([s0, s1, s2, s3]),
        };
        let h = hs.pop().ok_or(Error::BAD_STATE)?;
        Ok((Channel::from_handle(h), peer))
    }

    /// Waits for the next connection.
    pub fn accept(&self) -> Result<(Channel, u64)> {
        self.accept_deadline(None)
    }

    pub fn accept_deadline(&self, deadline: Option<Instant>) -> Result<(Channel, u64)> {
        loop {
            match self.try_accept() {
                Err(Error::SHOULD_WAIT) => {
                    self.0.as_handle().wait(signals::READABLE, deadline)?;
                }
                r => return r,
            }
        }
    }
}

impl AsHandle for Listener {
    fn as_handle(&self) -> &Handle {
        self.0.as_handle()
    }
}
