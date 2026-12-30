//! Linux's own CAN interfaces (SocketCAN): USB CAN adapters such as a CANable show up as `can0`, set up once with
//! `sudo ip link set can0 up type can bitrate 500000`. The bus monitor only reads frames from them (it never writes to the
//! socket, like the adapter's monitor mode); diagnostics (`canlink`, `--adapter can:can0`) send requests through them.
//!
//! An interface set to another bit rate than the vehicle's must not go on sending (ICA-107): every frame it sends is a
//! burst of errors to the modules on the bus, and they can set lost-communication codes. So the diagnostic socket asks
//! the kernel for its error frames (`watch_errors`: CAN_RAW_ERR_FILTER for no acknowledgment, protocol errors, the
//! controller's state and bus-off; `trouble_in` reads them), and the interface's own state and error counters are read
//! over rtnetlink before the first frame (`link_state`). `canlink` stops sending on either and says why.
//!
//! What the states and counters mean is the CAN standard's fault confinement (ISO 11898-1: error-active under 96,
//! the warning level from 96, error-passive from 128, bus-off past 255; a frame nobody acknowledges raises the
//! transmit counter only as far as 128 and never the receive counter, which is how an unanswered frame is told from a
//! wrong bit rate: `LinkState::no_ack_only`). The numbers are the kernel's own, checked against its headers
//! (linux/can/error.h, can/raw.h, can/netlink.h).

use crate::bus::Frame;
use std::io;
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
const AF_CAN: libc::c_int = 29;
#[cfg(unix)]
const CAN_RAW: libc::c_int = 1;
const CAN_EFF_FLAG: u32 = 0x8000_0000;
const CAN_RTR_FLAG: u32 = 0x4000_0000;
const CAN_ERR_FLAG: u32 = 0x2000_0000;

// linux/can/raw.h and linux/can/error.h: the error frames a raw socket may ask for, by class (in the frame's ID)
#[cfg(unix)]
const SOL_CAN_RAW: libc::c_int = 101;
#[cfg(unix)]
const CAN_RAW_ERR_FILTER: libc::c_int = 2;
#[cfg(unix)]
const CAN_RAW_FD_FRAMES: libc::c_int = 5;
/// A CAN FD frame's flags byte: bit rate switch.
const CANFD_BRS: u8 = 0x01;
const CAN_ERR_CRTL: u32 = 0x004;
const CAN_ERR_PROT: u32 = 0x008;
const CAN_ERR_ACK: u32 = 0x020;
const CAN_ERR_BUSOFF: u32 = 0x040;
/// The classes the diagnostic socket asks for: no acknowledgment, protocol errors, the controller's state, bus-off.
pub const ERR_FILTER: u32 = CAN_ERR_ACK | CAN_ERR_PROT | CAN_ERR_CRTL | CAN_ERR_BUSOFF;
// a controller error frame's second data byte: the error-warning and the error-passive level reached (receive, transmit)
const CAN_ERR_CRTL_WARNING: u8 = 0x04 | 0x08;
const CAN_ERR_CRTL_PASSIVE: u8 = 0x10 | 0x20;
/// The controller is back to error-active.
const CAN_ERR_CRTL_ACTIVE: u8 = 0x40;

#[cfg(unix)]
#[repr(C)]
struct SockaddrCan {
    family: libc::sa_family_t,
    ifindex: libc::c_int,
    /// The kernel's address union (transport protocol IDs or J1939), unused for raw sockets; 8-byte aligned like the kernel's.
    addr: [u64; 2],
}

#[cfg(unix)]
#[derive(Debug)]
pub struct CanSocket {
    fd: OwnedFd,
    /// The longest frame this socket carries: 64 data bytes once `enable_fd` took (CAN_RAW_FD_FRAMES), else classic.
    fd_len: Option<usize>,
    /// What the last error frame read reported of the bus, not yet taken (`Frames::take_trouble`).
    trouble: Option<crate::canlink::BusTrouble>,
}

/// What a frame from the kernel reports of the bus, when it is an error frame of a class the link acts on (ICA-107):
/// the worst it names, or that the controller is back to error-active (`Recovered`, which the link needs to know to
/// tell the warning level reached from the warning level come back down to). None for a data frame, and for an error
/// frame that says neither (a buffer overflow).
pub fn trouble_in(raw: &[u8; 16]) -> Option<crate::canlink::BusTrouble> {
    use crate::canlink::BusTrouble;
    let id = u32::from_ne_bytes([raw[0], raw[1], raw[2], raw[3]]);
    if id & CAN_ERR_FLAG == 0 {
        return None;
    }
    // the controller's state is the frame's second data byte
    let crtl = if id & CAN_ERR_CRTL != 0 { raw[9] } else { 0 };
    if id & CAN_ERR_BUSOFF != 0 {
        Some(BusTrouble::BusOff)
    } else if crtl & CAN_ERR_CRTL_PASSIVE != 0 {
        Some(BusTrouble::ErrorPassive)
    } else if crtl & CAN_ERR_CRTL_WARNING != 0 {
        Some(BusTrouble::ErrorWarning)
    } else if id & CAN_ERR_ACK != 0 {
        Some(BusTrouble::NoAck)
    } else if id & CAN_ERR_PROT != 0 {
        Some(BusTrouble::Protocol)
    } else if crtl & CAN_ERR_CRTL_ACTIVE != 0 {
        Some(BusTrouble::Recovered)
    } else {
        None
    }
}

/// Opens a raw CAN socket on an interface (`can0`, `vcan0`...), taking CAN FD frames as well when the interface carries them.
#[cfg(unix)]
pub fn open(ifname: &str) -> io::Result<CanSocket> {
    let name = std::ffi::CString::new(ifname)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "bad interface name"))?;
    let ifindex = unsafe { libc::if_nametoindex(name.as_ptr()) };
    if ifindex == 0 {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no network interface {ifname} (CAN interfaces: ip -brief link show type can)"),
        ));
    }
    let fd = unsafe { libc::socket(AF_CAN, libc::SOCK_RAW | libc::SOCK_CLOEXEC, CAN_RAW) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let sa = SockaddrCan {
        family: AF_CAN as libc::sa_family_t,
        ifindex: ifindex as libc::c_int,
        addr: [0; 2],
    };
    let r = unsafe {
        libc::bind(
            fd.as_raw_fd(),
            (&sa as *const SockaddrCan).cast(),
            std::mem::size_of::<SockaddrCan>() as libc::socklen_t,
        )
    };
    if r != 0 {
        let e = io::Error::last_os_error();
        return Err(io::Error::new(
            e.kind(),
            format!("{ifname}: {e} (is it a CAN interface, and up?)"),
        ));
    }
    let mut sock = CanSocket {
        fd,
        fd_len: None,
        trouble: None,
    };
    // an interface that carries CAN FD frames (mtu 72) is read and sent on in them too (ICA-190); any other stays classic
    sock.enable_fd(ifname);
    Ok(sock)
}

/// A classic CAN frame from the kernel's 16-byte `struct can_frame` (ID with flags, length, 3 reserved bytes, 8 data bytes).
/// Remote and error frames are skipped.
pub fn decode(raw: &[u8; 16], at: f64) -> Option<Frame> {
    decode_any(raw, at)
}

/// A frame from what the kernel gave: a 16-byte `struct can_frame` or a 72-byte `struct canfd_frame` (ID with flags, length
/// 0-64, flags, two reserved bytes, data), told apart by the size read (ICA-190). Remote and error frames are skipped.
pub fn decode_any(raw: &[u8], at: f64) -> Option<Frame> {
    if raw.len() != 16 && raw.len() != crate::isotpfd::FD_MTU {
        return None;
    }
    let id = u32::from_ne_bytes([raw[0], raw[1], raw[2], raw[3]]);
    if id & (CAN_RTR_FLAG | CAN_ERR_FLAG) != 0 {
        return None;
    }
    let ext = id & CAN_EFF_FLAG != 0;
    let len = (raw[4] as usize).min(if raw.len() == 16 { 8 } else { 64 });
    Some(Frame {
        id: if ext { id & 0x1FFF_FFFF } else { id & 0x7FF },
        ext,
        data: raw[8..8 + len].to_vec(),
        at,
    })
}

/// The kernel's `struct can_frame` for a classic data frame (at most 8 bytes; a 29-bit ID when `f.ext`).
pub fn encode(f: &Frame) -> io::Result<[u8; 16]> {
    let max = if f.ext { 0x1FFF_FFFF } else { 0x7FF };
    if f.id > max || f.data.len() > 8 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("not a CAN frame: ID {:X}, {} bytes", f.id, f.data.len()),
        ));
    }
    let mut raw = [0u8; 16];
    let id = if f.ext { f.id | CAN_EFF_FLAG } else { f.id };
    raw[..4].copy_from_slice(&id.to_ne_bytes());
    raw[4] = f.data.len() as u8;
    raw[8..8 + f.data.len()].copy_from_slice(&f.data);
    Ok(raw)
}

/// The kernel's `struct canfd_frame` for a frame of 9 to 64 data bytes, a length a data length code allows (ICA-190): ID with
/// flags, length, flags (BRS, bit rate switch, so the data goes at the faster rate where the interface has one), two
/// reserved bytes, 64 data bytes.
pub fn encode_fd(f: &Frame) -> io::Result<[u8; crate::isotpfd::FD_MTU]> {
    let max = if f.ext { 0x1FFF_FFFF } else { 0x7FF };
    if f.id > max
        || f.data.len() > crate::isotpfd::FD_MAX
        || crate::isotpfd::padded_len(f.data.len()) != Some(f.data.len())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "not a CAN FD frame: ID {:X}, {} bytes (8, 12, 16, 20, 24, 32, 48 or 64 are the lengths a frame has)",
                f.id,
                f.data.len()
            ),
        ));
    }
    let mut raw = [0u8; crate::isotpfd::FD_MTU];
    let id = if f.ext { f.id | CAN_EFF_FLAG } else { f.id };
    raw[..4].copy_from_slice(&id.to_ne_bytes());
    raw[4] = f.data.len() as u8;
    raw[5] = CANFD_BRS;
    raw[8..8 + f.data.len()].copy_from_slice(&f.data);
    Ok(raw)
}

/// The MTU of the interface `ifname` (SIOCGIFMTU): 16 for a classic CAN interface, 72 for one that carries CAN FD frames.
#[cfg(unix)]
pub fn mtu(ifname: &str) -> io::Result<usize> {
    #[repr(C)]
    struct IfReqMtu {
        name: [libc::c_char; libc::IF_NAMESIZE],
        mtu: libc::c_int,
        pad: [u8; 20],
    }
    if ifname.len() >= libc::IF_NAMESIZE || ifname.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bad interface name",
        ));
    }
    let mut req = IfReqMtu {
        name: [0; libc::IF_NAMESIZE],
        mtu: 0,
        pad: [0; 20],
    };
    for (d, b) in req.name.iter_mut().zip(ifname.bytes()) {
        *d = b as libc::c_char;
    }
    let fd = unsafe { libc::socket(AF_CAN, libc::SOCK_RAW | libc::SOCK_CLOEXEC, CAN_RAW) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let r = unsafe { libc::ioctl(fd.as_raw_fd(), libc::SIOCGIFMTU, &mut req) };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(req.mtu as usize)
}

#[cfg(unix)]
impl CanSocket {
    /// Takes CAN FD frames too (CAN_RAW_FD_FRAMES, ICA-190), when the interface carries them (its MTU is 72: a `vcan` set
    /// up with `ip link set vcan0 mtu 72`, or a CAN FD controller). False, and the socket stays classic, on an interface
    /// that does not, so a classic bus is never sent a frame it cannot carry.
    pub fn enable_fd(&mut self, ifname: &str) -> bool {
        if mtu(ifname).ok() != Some(crate::isotpfd::FD_MTU) {
            return false;
        }
        let on: libc::c_int = 1;
        let r = unsafe {
            libc::setsockopt(
                self.fd.as_raw_fd(),
                SOL_CAN_RAW,
                CAN_RAW_FD_FRAMES,
                (&on as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        if r == 0 {
            self.fd_len = Some(crate::isotpfd::FD_MAX);
        }
        r == 0
    }

    /// The next frame, waiting up to `timeout` (None: none came, or it was not a data frame).
    pub fn read(&self, timeout: Duration, at: f64) -> io::Result<Option<Frame>> {
        Ok(self
            .read_raw(timeout)?
            .and_then(|(raw, n)| decode_any(&raw[..n], at)))
    }

    /// The next frame as the kernel gives it (a 16-byte classic frame or a 72-byte FD one: the bytes and how many),
    /// waiting up to `timeout`.
    fn read_raw(&self, timeout: Duration) -> io::Result<Option<([u8; 72], usize)>> {
        let mut p = libc::pollfd {
            fd: self.fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let r = unsafe { libc::poll(&mut p, 1, timeout.as_millis().min(i32::MAX as u128) as i32) };
        if r < 0 {
            return Err(io::Error::last_os_error());
        }
        if r == 0 {
            return Ok(None);
        }
        let mut raw = [0u8; 72];
        let n = unsafe { libc::read(self.fd.as_raw_fd(), raw.as_mut_ptr().cast(), raw.len()) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(matches!(n as usize, 16 | 72).then_some((raw, n as usize)))
    }
}

/// A CAN interface carries the diagnostic link's frames (`canlink`): every frame written is one `struct can_frame`.
#[cfg(unix)]
impl crate::canlink::Frames for CanSocket {
    fn send(&mut self, f: &Frame) -> io::Result<()> {
        let raw = if f.data.len() > 8 {
            if self.fd_len.is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a CAN FD frame on an interface that is not set up for them (mtu 72)",
                ));
            }
            encode_fd(f)?.to_vec()
        } else {
            encode(f)?.to_vec()
        };
        let n = unsafe { libc::write(self.fd.as_raw_fd(), raw.as_ptr().cast(), raw.len()) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        if n as usize != raw.len() {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "the CAN interface took part of a frame",
            ));
        }
        Ok(())
    }

    fn recv(&mut self, timeout: Duration) -> io::Result<Option<Frame>> {
        // remote and error frames are skipped without ending the wait
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let Some(raw) = self.read_raw(left)? else {
                return Ok(None);
            };
            if let Some(f) = decode_any(&raw.0[..raw.1], 0.0) {
                return Ok(Some(f));
            }
            // an error frame the link acts on (ICA-107) ends this wait at once: the link asks `take_trouble`, and
            // either stops or, for a controller only coming back down, goes on listening
            if let Some(t) = <[u8; 16]>::try_from(&raw.0[..16])
                .ok()
                .and_then(|r| trouble_in(&r))
            {
                self.trouble = Some(t);
                return Ok(None);
            }
            // (a skipped frame ends nothing: with no time left, `read_raw` still answers None once nothing is queued, so
            // a drain at zero timeout reads on past remote frames to the end of what is queued, ICA-241)
        }
    }

    /// Asks the kernel for this socket's error frames (ICA-107: `ERR_FILTER`), which a raw socket does not get unasked.
    fn watch_errors(&mut self) -> io::Result<()> {
        let r = unsafe {
            libc::setsockopt(
                self.fd.as_raw_fd(),
                SOL_CAN_RAW,
                CAN_RAW_ERR_FILTER,
                (&ERR_FILTER as *const u32).cast(),
                std::mem::size_of::<u32>() as libc::socklen_t,
            )
        };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn take_trouble(&mut self) -> Option<crate::canlink::BusTrouble> {
        self.trouble.take()
    }

    fn fd_len(&self) -> Option<usize> {
        self.fd_len
    }

    /// The state and error counters of the interface this socket is bound to (by its index), as the kernel tells them
    /// over rtnetlink. None for an interface with no CAN data (a vcan) or when the kernel does not answer.
    fn link_state(&mut self) -> Option<LinkState> {
        link_state_in(&getlink_index(self.bound()?)?)
    }

    /// The interface this socket is bound to (by its index, which a rename does not change, so a name given to another
    /// interface since opening does not change the answer), judged as `Target::wired` judges a CAN interface: a CAN
    /// adapter sysfs puts on USB.
    fn wired(&self) -> bool {
        self.sockname().is_some_and(|sa| {
            bound_on_usb(&crate::port::ThisComputer, sa.family, sa.ifindex, &name_of)
        })
    }
}

#[cfg(unix)]
impl CanSocket {
    /// The address this socket is bound to, as getsockname gives it.
    fn sockname(&self) -> Option<SockaddrCan> {
        let mut sa = SockaddrCan {
            family: 0,
            ifindex: 0,
            addr: [0; 2],
        };
        let mut len = std::mem::size_of::<SockaddrCan>() as libc::socklen_t;
        let r = unsafe {
            libc::getsockname(
                self.fd.as_raw_fd(),
                (&mut sa as *mut SockaddrCan).cast(),
                &mut len,
            )
        };
        (r == 0).then_some(sa)
    }

    /// The index of the CAN interface this socket is bound to.
    fn bound(&self) -> Option<libc::c_uint> {
        let sa = self.sockname()?;
        (sa.family == AF_CAN as libc::sa_family_t && sa.ifindex > 0)
            .then_some(sa.ifindex as libc::c_uint)
    }
}

/// The interface numbered `index` now, by its name (if_indextoname).
#[cfg(unix)]
fn name_of(index: libc::c_uint) -> Option<String> {
    let mut name = [0 as libc::c_char; libc::IF_NAMESIZE];
    if unsafe { libc::if_indextoname(index, name.as_mut_ptr()) }.is_null() {
        return None;
    }
    let name = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) };
    name.to_str().ok().map(str::to_string)
}

/// Whether a CAN socket bound as getsockname says (`family`, `ifindex`) is on a CAN adapter on USB: a CAN socket's
/// address, an interface bound (index above 0), whose name now (`name_of`) is a CAN interface `pc`'s sysfs puts on USB
/// (`Target::Can(..).wired_on`).
#[cfg(unix)]
fn bound_on_usb(
    pc: &dyn crate::port::Computer,
    family: libc::sa_family_t,
    ifindex: libc::c_int,
    name_of: &dyn Fn(libc::c_uint) -> Option<String>,
) -> bool {
    family == AF_CAN as libc::sa_family_t
        && ifindex > 0
        && name_of(ifindex as libc::c_uint)
            .is_some_and(|n| crate::port::Target::Can(n).wired_on(pc))
}

// rtnetlink (linux/rtnetlink.h, if_link.h, can/netlink.h): the link's CAN bit timing
const RTM_NEWLINK: u16 = 16;
#[cfg(unix)]
const RTM_GETLINK: u16 = 18;
#[cfg(unix)]
const NLM_F_REQUEST: u16 = 1;
const NLMSG_HDR: usize = 16;
const IFINFOMSG: usize = 16;
const IFLA_LINKINFO: u16 = 18;
const IFLA_INFO_DATA: u16 = 2;
const IFLA_CAN_BITTIMING: u16 = 1;
const IFLA_CAN_STATE: u16 = 4;
const IFLA_CAN_BERR_COUNTER: u16 = 8;

/// A CAN controller's state as the kernel tells it (linux/can/netlink.h, `enum can_state`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanState {
    /// Working: both error counters under 96.
    ErrorActive,
    /// An error counter at 96 or more.
    ErrorWarning,
    /// An error counter at 128 or more: the controller no longer signals the errors it sees.
    ErrorPassive,
    /// The transmit error counter past 255: the controller has taken itself off the bus.
    BusOff,
    /// The interface is down.
    Stopped,
    Sleeping,
}

impl CanState {
    fn from_kernel(n: u32) -> Option<CanState> {
        Some(match n {
            0 => CanState::ErrorActive,
            1 => CanState::ErrorWarning,
            2 => CanState::ErrorPassive,
            3 => CanState::BusOff,
            4 => CanState::Stopped,
            5 => CanState::Sleeping,
            _ => return None,
        })
    }

    /// As `ip -details link show` writes it.
    pub fn words(self) -> &'static str {
        match self {
            CanState::ErrorActive => "error-active",
            CanState::ErrorWarning => "error-warning",
            CanState::ErrorPassive => "error-passive",
            CanState::BusOff => "bus-off",
            CanState::Stopped => "stopped",
            CanState::Sleeping => "sleeping",
        }
    }
}

/// What the kernel says of a CAN interface (ICA-107): the bit rate it was set up with, its controller's state and its
/// error counters. Each None when the kernel's answer does not carry it (a driver without counters, a vcan).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinkState {
    pub bitrate: Option<u32>,
    pub state: Option<CanState>,
    /// The controller's error counters: (transmit, receive).
    pub errors: Option<(u16, u16)>,
}

impl LinkState {
    /// The state and counters in words: "error-passive, transmit errors 136, receive errors 0".
    pub fn words(&self) -> String {
        let mut w: Vec<String> = self.state.iter().map(|s| s.words().to_string()).collect();
        if let Some((tx, rx)) = self.errors {
            w.push(format!("transmit errors {tx}, receive errors {rx}"));
        }
        w.join(", ")
    }

    /// Whether this is what a frame nobody acknowledged leaves behind, and nothing worse: the warning level or
    /// error-passive, with no receive errors and the transmit counter at 128 or under. The ignition off or a plug not
    /// seated does that (the standard stops counting an unacknowledged frame at 128, and it never touches the receive
    /// counter); a wrong bit rate gives receive errors (the bus's frames do not read) or takes the transmit counter past
    /// 128. Without counters it cannot be told, and is not this.
    pub fn no_ack_only(&self) -> bool {
        matches!(
            self.state,
            Some(CanState::ErrorWarning | CanState::ErrorPassive)
        ) && self.errors.is_some_and(|(tx, rx)| rx == 0 && tx <= 128)
    }

    /// Whether the interface's controller is not error-active: already at the error-warning level, error-passive or
    /// bus-off, or the interface down. The link sends nothing on bus-off or down, and on the other two only when they
    /// are `no_ack_only`.
    pub fn troubled(&self) -> bool {
        matches!(
            self.state,
            Some(
                CanState::ErrorWarning
                    | CanState::ErrorPassive
                    | CanState::BusOff
                    | CanState::Stopped
            )
        )
    }
}

/// The bit rate an interface was set up with (`ip link set can0 type can bitrate N`), as the kernel tells it over rtnetlink
/// (ICA-68). None for an interface without CAN bit timing (vcan) or when the kernel does not answer.
pub fn bitrate(ifname: &str) -> Option<u32> {
    bitrate_in(&getlink(ifname)?)
}

/// An interface's bit rate, state and error counters (ICA-107), from the same rtnetlink answer the bit rate is read from.
/// None for an interface with no CAN data (vcan) or when the kernel does not answer.
pub fn link_state(ifname: &str) -> Option<LinkState> {
    link_state_in(&getlink(ifname)?)
}

/// The kernel's answer to RTM_GETLINK for one interface (read only: nothing is sent on the interface).
#[cfg(unix)]
fn getlink(ifname: &str) -> Option<Vec<u8>> {
    let name = std::ffi::CString::new(ifname).ok()?;
    let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
    if index == 0 {
        return None;
    }
    getlink_index(index)
}

/// `getlink` for the interface numbered `index`.
#[cfg(unix)]
fn getlink_index(index: libc::c_uint) -> Option<Vec<u8>> {
    let fd = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            libc::NETLINK_ROUTE,
        )
    };
    if fd < 0 {
        return None;
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut req = Vec::with_capacity(NLMSG_HDR + IFINFOMSG);
    req.extend_from_slice(&((NLMSG_HDR + IFINFOMSG) as u32).to_ne_bytes());
    req.extend_from_slice(&RTM_GETLINK.to_ne_bytes());
    req.extend_from_slice(&NLM_F_REQUEST.to_ne_bytes());
    req.extend_from_slice(&1u32.to_ne_bytes()); // sequence
    req.extend_from_slice(&0u32.to_ne_bytes()); // port: the kernel's
    req.extend_from_slice(&[libc::AF_UNSPEC as u8, 0, 0, 0]); // family, pad, type
    req.extend_from_slice(&(index as i32).to_ne_bytes());
    req.extend_from_slice(&[0; 8]); // flags, change
    let sent = unsafe { libc::send(fd.as_raw_fd(), req.as_ptr().cast(), req.len(), 0) };
    if sent != req.len() as isize {
        return None;
    }
    let mut pfd = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    if unsafe { libc::poll(&mut pfd, 1, 1000) } <= 0 {
        return None;
    }
    let mut buf = vec![0u8; 32 << 10];
    let n = unsafe { libc::recv(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
    if n <= 0 {
        return None;
    }
    buf.truncate(n as usize);
    Some(buf)
}

/// The attributes in `b`: (type without the nested and byte-order flags, payload).
fn attributes(mut b: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = Vec::new();
    while b.len() >= 4 {
        let len = u16::from_ne_bytes([b[0], b[1]]) as usize;
        let kind = u16::from_ne_bytes([b[2], b[3]]) & 0x3fff;
        if len < 4 || len > b.len() {
            break;
        }
        out.push((kind, &b[4..len]));
        b = &b[((len + 3) & !3).min(b.len())..];
    }
    out
}

/// The CAN attributes in the kernel's answer to RTM_GETLINK: the link's IFLA_LINKINFO, its IFLA_INFO_DATA. None for
/// anything else (an error, another kind of link, a vcan, which has no data).
fn can_data(answer: &[u8]) -> Option<Vec<(u16, &[u8])>> {
    if answer.len() < NLMSG_HDR + IFINFOMSG {
        return None;
    }
    let len = (u32::from_ne_bytes(answer[0..4].try_into().ok()?) as usize).min(answer.len());
    if u16::from_ne_bytes([answer[4], answer[5]]) != RTM_NEWLINK || len < NLMSG_HDR + IFINFOMSG {
        return None;
    }
    let link = attributes(&answer[NLMSG_HDR + IFINFOMSG..len]);
    let info = link.iter().find(|(k, _)| *k == IFLA_LINKINFO)?.1;
    let data = attributes(info)
        .into_iter()
        .find(|(k, _)| *k == IFLA_INFO_DATA)?
        .1;
    Some(attributes(data))
}

/// The bit rate in the kernel's answer to RTM_GETLINK: the first field of its IFLA_CAN_BITTIMING. None for anything else
/// (an error, another kind of link, vcan).
pub fn bitrate_in(answer: &[u8]) -> Option<u32> {
    let data = can_data(answer)?;
    let timing = data.iter().find(|(k, _)| *k == IFLA_CAN_BITTIMING)?.1;
    let rate = u32::from_ne_bytes(timing.get(0..4)?.try_into().ok()?);
    (rate > 0).then_some(rate)
}

/// The bit rate, the controller's state (IFLA_CAN_STATE) and its error counters (IFLA_CAN_BERR_COUNTER: transmit, then
/// receive, 16 bits each) in the kernel's answer to RTM_GETLINK (ICA-107). None when the answer has no CAN data at all;
/// a field the answer does not carry (or a state number the kernel has added since) is None in it.
pub fn link_state_in(answer: &[u8]) -> Option<LinkState> {
    let data = can_data(answer)?;
    let of = |kind: u16| data.iter().find(|(k, _)| *k == kind).map(|(_, v)| *v);
    Some(LinkState {
        bitrate: bitrate_in(answer),
        state: of(IFLA_CAN_STATE)
            .and_then(|v| Some(u32::from_ne_bytes(v.get(0..4)?.try_into().ok()?)))
            .and_then(CanState::from_kernel),
        errors: of(IFLA_CAN_BERR_COUNTER).and_then(|v| {
            Some((
                u16::from_ne_bytes(v.get(0..2)?.try_into().ok()?),
                u16::from_ne_bytes(v.get(2..4)?.try_into().ok()?),
            ))
        }),
    })
}

/// SocketCAN is Linux's own: no other system has these interfaces, so none is opened and the kernel says nothing of one.
#[cfg(not(unix))]
mod elsewhere {
    use super::*;

    #[derive(Debug)]
    pub enum CanSocket {}

    impl CanSocket {
        pub fn read(&self, _: std::time::Duration, _: f64) -> io::Result<Option<Frame>> {
            match *self {}
        }
    }

    impl crate::canlink::Frames for CanSocket {
        fn send(&mut self, _: &Frame) -> io::Result<()> {
            match *self {}
        }

        fn recv(&mut self, _: std::time::Duration) -> io::Result<Option<Frame>> {
            match *self {}
        }
    }

    fn linux_only() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "CAN interfaces (SocketCAN) are Linux's: on this system use an OBD adapter",
        )
    }

    pub fn open(_ifname: &str) -> io::Result<CanSocket> {
        Err(linux_only())
    }

    pub fn mtu(_ifname: &str) -> io::Result<usize> {
        Err(linux_only())
    }

    pub(super) fn getlink(_ifname: &str) -> Option<Vec<u8>> {
        None
    }
}
#[cfg(not(unix))]
use elsewhere::getlink;
#[cfg(not(unix))]
pub use elsewhere::{mtu, open, CanSocket};

#[cfg(test)]
mod tests {
    use super::*;

    /// ICA-206: a CAN socket is judged by the interface it is bound to, by its index, read on a made-up laptop whose
    /// CANable (on USB) is can0 and whose vcan0 is virtual: bound to the CANable it is wired; to the vcan, to no
    /// interface, to one gone, or not a CAN socket at all, it is not.
    #[cfg(unix)]
    #[test]
    fn a_can_socket_is_judged_by_the_interface_it_is_bound_to() {
        let pc = crate::port::tests::laptop();
        let names = |i: libc::c_uint| match i {
            3 => Some("can0".to_string()),
            4 => Some("vcan0".to_string()),
            _ => None,
        };
        let can = AF_CAN as libc::sa_family_t;
        assert!(bound_on_usb(&pc, can, 3, &names));
        assert!(!bound_on_usb(&pc, can, 4, &names), "a vcan");
        assert!(
            !bound_on_usb(&pc, can, 0, &names),
            "bound to every interface"
        );
        assert!(!bound_on_usb(&pc, can, 9, &names), "an interface gone");
        assert!(!bound_on_usb(
            &pc,
            libc::AF_INET as libc::sa_family_t,
            3,
            &names
        ));
    }

    /// One attribute, padded to four bytes as the kernel writes it.
    fn attr(kind: u16, payload: &[u8]) -> Vec<u8> {
        let mut a = ((4 + payload.len()) as u16).to_ne_bytes().to_vec();
        a.extend_from_slice(&kind.to_ne_bytes());
        a.extend_from_slice(payload);
        while !a.len().is_multiple_of(4) {
            a.push(0);
        }
        a
    }

    /// The kernel's answer to RTM_GETLINK for a link with these attributes.
    fn answer(kind: u16, attrs: &[u8]) -> Vec<u8> {
        let mut m = ((NLMSG_HDR + IFINFOMSG + attrs.len()) as u32)
            .to_ne_bytes()
            .to_vec();
        m.extend_from_slice(&kind.to_ne_bytes());
        m.extend_from_slice(&[0; 10]);
        m.extend_from_slice(&[0; IFINFOMSG]);
        m.extend_from_slice(attrs);
        m
    }

    /// ICA-68: the bit rate is read out of a parsed netlink answer as the kernel lays it out: IFLA_IFNAME and IFLA_MTU
    /// first, then IFLA_LINKINFO (nested) with IFLA_INFO_KIND "can" and IFLA_INFO_DATA (nested) holding the state and the
    /// bit timing. A vcan link (no data), an error message and a cut answer give none.
    #[test]
    fn the_bit_rate_from_the_kernels_answer() {
        let mut timing = 250_000u32.to_ne_bytes().to_vec();
        timing.extend_from_slice(&[0; 28]); // sample point, tq, segments, sjw, brp
        let data = [
            attr(2, &0u32.to_ne_bytes()),
            attr(IFLA_CAN_BITTIMING, &timing),
        ]
        .concat();
        let info = [attr(1, b"can\0"), attr(IFLA_INFO_DATA | 0x8000, &data)].concat();
        let link = [
            attr(3, b"can0\0"),
            attr(4, &16u32.to_ne_bytes()),
            attr(IFLA_LINKINFO | 0x8000, &info),
        ]
        .concat();
        let a = answer(RTM_NEWLINK, &link);
        assert_eq!(bitrate_in(&a), Some(250_000));
        let vcan = answer(
            RTM_NEWLINK,
            &[
                attr(3, b"vcan0\0"),
                attr(IFLA_LINKINFO, &attr(1, b"vcan\0")),
            ]
            .concat(),
        );
        assert_eq!(bitrate_in(&vcan), None);
        assert_eq!(bitrate_in(&answer(2, &link)), None, "an error message");
        assert_eq!(bitrate_in(&a[..a.len() - 20]), None, "cut short");
        assert_eq!(bitrate_in(&[]), None);
        // a made-up length longer than the answer does not read past it
        let mut long = a.clone();
        long[..4].copy_from_slice(&9999u32.to_ne_bytes());
        assert_eq!(bitrate_in(&long), Some(250_000));
    }

    /// ICA-107: the controller's state and error counters are read out of the same answer, laid out as the kernel
    /// writes a `can` link's data: IFLA_CAN_BITTIMING (1), IFLA_CAN_BITTIMING_CONST (2), IFLA_CAN_CLOCK (3),
    /// IFLA_CAN_STATE (4), IFLA_CAN_CTRLMODE (5), IFLA_CAN_RESTART_MS (6), IFLA_CAN_BERR_COUNTER (8). A vcan link, an
    /// error message and an answer cut before the data give none; a link without counters gives its state alone.
    #[test]
    fn the_state_and_error_counters_from_the_kernels_answer() {
        let link = |state: u32, counters: Option<(u16, u16)>| {
            let mut timing = 500_000u32.to_ne_bytes().to_vec();
            timing.extend_from_slice(&[0; 28]);
            let mut data = [
                attr(IFLA_CAN_BITTIMING, &timing),
                attr(2, &[0; 48]),
                attr(3, &8_000_000u32.to_ne_bytes()),
                attr(IFLA_CAN_STATE, &state.to_ne_bytes()),
                attr(5, &[0; 8]),
                attr(6, &0u32.to_ne_bytes()),
            ]
            .concat();
            if let Some((tx, rx)) = counters {
                data.extend(attr(
                    IFLA_CAN_BERR_COUNTER,
                    &[tx.to_ne_bytes(), rx.to_ne_bytes()].concat(),
                ));
            }
            let info = [attr(1, b"can\0"), attr(IFLA_INFO_DATA | 0x8000, &data)].concat();
            answer(
                RTM_NEWLINK,
                &[
                    attr(3, b"can0\0"),
                    attr(4, &16u32.to_ne_bytes()),
                    attr(IFLA_LINKINFO | 0x8000, &info),
                ]
                .concat(),
            )
        };
        let passive = link_state_in(&link(2, Some((136, 3)))).unwrap();
        assert_eq!(
            passive,
            LinkState {
                bitrate: Some(500_000),
                state: Some(CanState::ErrorPassive),
                errors: Some((136, 3)),
            }
        );
        assert_eq!(
            passive.words(),
            "error-passive, transmit errors 136, receive errors 3"
        );
        assert!(passive.troubled());
        for (n, state, troubled) in [
            (0, CanState::ErrorActive, false),
            (1, CanState::ErrorWarning, true),
            (2, CanState::ErrorPassive, true),
            (3, CanState::BusOff, true),
            (4, CanState::Stopped, true),
            (5, CanState::Sleeping, false),
        ] {
            let s = link_state_in(&link(n, Some((0, 0)))).unwrap();
            assert_eq!((s.state, s.troubled()), (Some(state), troubled), "{n}");
        }
        // what an unacknowledged frame leaves (the ignition off) against what a wrong bit rate leaves
        for (n, tx, rx, no_ack) in [
            (2, 128, 0, true),
            (1, 127, 0, true),
            (1, 96, 0, true),
            (2, 136, 0, false),
            (2, 128, 1, false),
            (1, 104, 17, false),
            (0, 0, 0, false),
            (3, 128, 0, false),
            (4, 0, 0, false),
        ] {
            let s = link_state_in(&link(n, Some((tx, rx)))).unwrap();
            assert_eq!(s.no_ack_only(), no_ack, "state {n}, tx {tx}, rx {rx}");
        }
        assert!(
            !link_state_in(&link(2, None)).unwrap().no_ack_only(),
            "no counters: it cannot be told"
        );
        // a driver that reports no counters, and a state number from a newer kernel
        let bare = link_state_in(&link(0, None)).unwrap();
        assert_eq!(
            (bare.state, bare.errors),
            (Some(CanState::ErrorActive), None)
        );
        assert_eq!(bare.words(), "error-active");
        let newer = link_state_in(&link(9, Some((1, 2)))).unwrap();
        assert_eq!((newer.state, newer.troubled()), (None, false));
        // the bit rate is still read from it
        assert_eq!(bitrate_in(&link(2, Some((136, 3)))), Some(500_000));
        let vcan = answer(
            RTM_NEWLINK,
            &[
                attr(3, b"vcan0\0"),
                attr(IFLA_LINKINFO, &attr(1, b"vcan\0")),
            ]
            .concat(),
        );
        assert_eq!(link_state_in(&vcan), None);
        let a = link(2, Some((136, 3)));
        assert_eq!(
            link_state_in(&answer(2, &a[32..])),
            None,
            "an error message"
        );
        assert_eq!(link_state_in(&a[..40]), None, "cut short");
        assert_eq!(link_state_in(&[]), None);
        assert_eq!(link_state("no-such-can9"), None);
        assert_eq!(link_state("lo"), None, "not a CAN interface");
    }

    /// ICA-107: the kernel's error frames, by class (the frame's ID) and the controller's state (its second data
    /// byte): the worst a frame names is what it says; a data frame, a buffer overflow and the controller back to
    /// error-active are no reason to stop.
    #[test]
    fn what_an_error_frame_says() {
        use crate::canlink::BusTrouble;
        let frame = |class: u32, crtl: u8| {
            let mut raw = [0u8; 16];
            raw[..4].copy_from_slice(&(class | CAN_ERR_FLAG).to_ne_bytes());
            raw[4] = 8;
            raw[9] = crtl;
            raw
        };
        assert_eq!(trouble_in(&frame(CAN_ERR_ACK, 0)), Some(BusTrouble::NoAck));
        assert_eq!(
            trouble_in(&frame(CAN_ERR_PROT, 0)),
            Some(BusTrouble::Protocol)
        );
        // a bus error comes with the protocol class (0x080 | 0x008)
        assert_eq!(trouble_in(&frame(0x088, 0)), Some(BusTrouble::Protocol));
        assert_eq!(
            trouble_in(&frame(CAN_ERR_CRTL, 0x08)),
            Some(BusTrouble::ErrorWarning)
        );
        assert_eq!(
            trouble_in(&frame(CAN_ERR_CRTL, 0x04)),
            Some(BusTrouble::ErrorWarning)
        );
        assert_eq!(
            trouble_in(&frame(CAN_ERR_CRTL, 0x20)),
            Some(BusTrouble::ErrorPassive)
        );
        assert_eq!(
            trouble_in(&frame(CAN_ERR_CRTL | CAN_ERR_ACK, 0x28)),
            Some(BusTrouble::ErrorPassive),
            "the worst it names"
        );
        assert_eq!(
            trouble_in(&frame(CAN_ERR_BUSOFF, 0)),
            Some(BusTrouble::BusOff)
        );
        assert_eq!(
            trouble_in(&frame(CAN_ERR_BUSOFF | CAN_ERR_CRTL, 0x20)),
            Some(BusTrouble::BusOff)
        );
        assert_eq!(
            trouble_in(&frame(CAN_ERR_CRTL, 0x01)),
            None,
            "a receive overflow"
        );
        assert_eq!(
            trouble_in(&frame(CAN_ERR_CRTL, 0x40)),
            Some(BusTrouble::Recovered),
            "back to error-active: said, so the link knows where a later warning comes from"
        );
        assert_eq!(
            trouble_in(&frame(CAN_ERR_CRTL | CAN_ERR_ACK, 0x40)),
            Some(BusTrouble::NoAck),
            "trouble comes first"
        );
        assert_eq!(
            trouble_in(&frame(0x002, 0)),
            None,
            "lost arbitration is not asked for"
        );
        // a state byte without the controller class is not a state
        assert_eq!(
            trouble_in(&frame(CAN_ERR_ACK, 0x20)),
            Some(BusTrouble::NoAck)
        );
        let mut data = [0u8; 16];
        data[..4].copy_from_slice(&0x7E8u32.to_ne_bytes());
        data[9] = 0x20;
        assert_eq!(trouble_in(&data), None, "a data frame");
        assert_eq!(ERR_FILTER, 0x06C, "ACK, protocol, controller and bus-off");
        // an error frame is still no data frame
        assert!(decode(&frame(CAN_ERR_ACK, 0), 0.0).is_none());
    }

    /// The request is one the kernel answers: the loopback interface's link (read only, nothing sent on any network) comes
    /// back as RTM_NEWLINK with its name, and has no CAN bit timing; an interface that does not exist gives none.
    #[cfg(unix)]
    #[test]
    fn the_kernel_answers_the_request() {
        let a = getlink("lo").expect("an answer for lo");
        assert_eq!(u16::from_ne_bytes([a[4], a[5]]), RTM_NEWLINK);
        let len = (u32::from_ne_bytes(a[0..4].try_into().unwrap()) as usize).min(a.len());
        let name = attributes(&a[NLMSG_HDR + IFINFOMSG..len])
            .into_iter()
            .find(|(k, _)| *k == 3)
            .map(|(_, v)| v.to_vec());
        assert_eq!(name.as_deref(), Some(&b"lo\0"[..]));
        assert_eq!(bitrate("lo"), None);
        assert_eq!(bitrate("no-such-can9"), None);
    }

    #[test]
    fn frames_from_the_kernel() {
        let mut raw = [0u8; 16];
        raw[..4].copy_from_slice(&0x2C4u32.to_ne_bytes());
        raw[4] = 3;
        raw[8..11].copy_from_slice(&[0x03, 0x1A, 0xF8]);
        assert_eq!(
            decode(&raw, 1.5).unwrap(),
            Frame {
                id: 0x2C4,
                ext: false,
                data: vec![0x03, 0x1A, 0xF8],
                at: 1.5
            }
        );
        raw[..4].copy_from_slice(&(0x18DA_F110u32 | CAN_EFF_FLAG).to_ne_bytes());
        let e = decode(&raw, 0.0).unwrap();
        assert_eq!((e.id, e.ext), (0x18DA_F110, true));
        raw[..4].copy_from_slice(&(0x123u32 | CAN_ERR_FLAG).to_ne_bytes());
        assert!(decode(&raw, 0.0).is_none(), "error frames are not data");
        // what Icarus writes reads back the same; IDs and lengths a classic frame cannot carry are refused
        for f in [
            Frame {
                id: 0x7DF,
                ext: false,
                data: vec![0x02, 0x01, 0x00, 0, 0, 0, 0, 0],
                at: 0.0,
            },
            Frame {
                id: 0x18DA_10F1,
                ext: true,
                data: vec![0x03, 0x22, 0xF1, 0x87],
                at: 0.0,
            },
        ] {
            assert_eq!(decode(&encode(&f).unwrap(), 0.0).unwrap(), f);
        }
        let bad = |id, ext, n| {
            encode(&Frame {
                id,
                ext,
                data: vec![0; n],
                at: 0.0,
            })
            .is_err()
        };
        assert!(bad(0x800, false, 1) && bad(0x2000_0000, true, 1) && bad(0x7E0, false, 9));
        #[cfg(unix)]
        assert_eq!(
            std::mem::size_of::<SockaddrCan>(),
            24,
            "the kernel's struct sockaddr_can"
        );
        assert!(open("no-such-can9")
            .unwrap_err()
            .to_string()
            .contains(if cfg!(unix) {
                "no network interface"
            } else {
                "Linux's"
            }));
    }
}
