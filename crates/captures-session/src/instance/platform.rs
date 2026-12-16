use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{
        io::{Read, Write},
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
            unix::net::{UnixListener, UnixStream},
        },
    };

    #[derive(Clone, Debug)]
    pub(crate) struct Endpoint(PathBuf);

    impl Endpoint {
        pub(crate) fn new(path: &Path, _key: &str) -> Self {
            Self(path.to_owned())
        }
    }

    pub(crate) struct StopSignal {
        stopped: Arc<AtomicBool>,
        write_fd: OwnedFd,
    }

    pub(crate) struct StopRx {
        stopped: Arc<AtomicBool>,
        read_fd: OwnedFd,
    }

    impl StopSignal {
        pub(crate) fn signal(&self) {
            self.stopped.store(true, Ordering::Release);
            let byte = [1_u8];
            // SAFETY: `write_fd` is a valid open non-blocking pipe write end.
            let _ = unsafe { libc::write(self.write_fd.as_raw_fd(), byte.as_ptr().cast(), 1) };
        }
    }

    impl StopRx {
        pub(crate) fn is_stopped(&self) -> bool {
            self.stopped.load(Ordering::Acquire)
        }

        fn raw_fd(&self) -> RawFd {
            self.read_fd.as_raw_fd()
        }
    }

    pub(crate) fn stop_channel() -> io::Result<(StopSignal, StopRx)> {
        let mut fds = [0_i32; 2];
        // SAFETY: `fds` is a valid 2-element output array for `pipe`.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: both descriptors were returned by `pipe` and are owned here.
        let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        for fd in [read_fd.as_raw_fd(), write_fd.as_raw_fd()] {
            // SAFETY: valid owned fd; sets CLOEXEC and NONBLOCK portably on Linux & macOS.
            unsafe {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags >= 0 {
                    let _ = libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
                }
                let status = libc::fcntl(fd, libc::F_GETFL);
                if status >= 0 {
                    let _ = libc::fcntl(fd, libc::F_SETFL, status | libc::O_NONBLOCK);
                }
            }
        }
        let stopped = Arc::new(AtomicBool::new(false));
        Ok((
            StopSignal {
                stopped: stopped.clone(),
                write_fd,
            },
            StopRx { stopped, read_fd },
        ))
    }

    pub(crate) struct Listener {
        listener: UnixListener,
        stop: StopRx,
    }

    impl Listener {
        pub(crate) fn bind(endpoint: &Endpoint, stop: StopRx) -> io::Result<Self> {
            // The containing 0700 directory is the portability boundary.
            let listener = UnixListener::bind(&endpoint.0)?;
            listener.set_nonblocking(true)?;
            Ok(Self { listener, stop })
        }

        /// Wait for a client connection without polling, returning `Ok(None)`
        /// immediately when `stop` is signaled.
        pub(crate) fn accept(&mut self) -> io::Result<Option<ServerConn<'_>>> {
            loop {
                if self.stop.is_stopped() {
                    return Ok(None);
                }
                match self.listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(true)?;
                        return Ok(Some(ServerConn {
                            stream,
                            stop: &self.stop,
                        }));
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        let mut pfds = [
                            libc::pollfd {
                                fd: self.listener.as_raw_fd(),
                                events: libc::POLLIN,
                                revents: 0,
                            },
                            libc::pollfd {
                                fd: self.stop.raw_fd(),
                                events: libc::POLLIN,
                                revents: 0,
                            },
                        ];
                        // SAFETY: valid 2-element pollfd slice; blocks indefinitely until activity.
                        let ready = unsafe {
                            libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, -1)
                        };
                        if ready < 0 {
                            let err = io::Error::last_os_error();
                            if err.kind() == io::ErrorKind::Interrupted {
                                continue;
                            }
                            return Err(err);
                        }
                        if pfds[1].revents != 0 || self.stop.is_stopped() {
                            return Ok(None);
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => return Err(error),
                }
            }
        }
    }

    pub(crate) struct ServerConn<'a> {
        stream: UnixStream,
        stop: &'a StopRx,
    }

    impl ServerConn<'_> {
        pub(crate) fn read_exact_until(
            &mut self,
            buf: &mut [u8],
            deadline: Instant,
        ) -> io::Result<()> {
            read_exact_nb(&mut self.stream, buf, Some(self.stop), deadline)
        }

        pub(crate) fn write_all_until(&mut self, buf: &[u8], deadline: Instant) -> io::Result<()> {
            write_all_nb(&mut self.stream, buf, Some(self.stop), deadline)
        }

        pub(crate) fn finish_ack(&mut self, _deadline: Instant) {}
    }

    pub(crate) struct ClientStream {
        stream: UnixStream,
    }

    impl ClientStream {
        pub(crate) fn connect(endpoint: &Endpoint, _timeout: Duration) -> io::Result<Self> {
            let stream = UnixStream::connect(&endpoint.0)?;
            stream.set_nonblocking(true)?;
            Ok(Self { stream })
        }

        pub(crate) fn read_exact_until(
            &mut self,
            buf: &mut [u8],
            deadline: Instant,
        ) -> io::Result<()> {
            read_exact_nb(&mut self.stream, buf, None, deadline)
        }

        pub(crate) fn write_all_until(&mut self, buf: &[u8], deadline: Instant) -> io::Result<()> {
            write_all_nb(&mut self.stream, buf, None, deadline)
        }
    }

    fn poll_ready(
        fd: RawFd,
        events: libc::c_short,
        stop: Option<&StopRx>,
        deadline: Instant,
    ) -> io::Result<()> {
        loop {
            if stop.is_some_and(StopRx::is_stopped) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Native IPC cancelled",
                ));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Native IPC exchange timed out",
                ));
            }
            let timeout_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
            let mut pfds = [
                libc::pollfd {
                    fd,
                    events,
                    revents: 0,
                },
                libc::pollfd {
                    fd: stop.map_or(-1, StopRx::raw_fd),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            let count: libc::nfds_t = if stop.is_some() { 2 } else { 1 };
            // SAFETY: `pfds` contains `count` valid pollfd entries.
            let ready = unsafe { libc::poll(pfds.as_mut_ptr(), count, timeout_ms) };
            if ready < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if ready == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Native IPC exchange timed out",
                ));
            }
            if stop.is_some() && (pfds[1].revents != 0 || stop.is_some_and(StopRx::is_stopped)) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Native IPC cancelled",
                ));
            }
            if pfds[0].revents != 0 {
                return Ok(());
            }
        }
    }

    fn read_exact_nb(
        stream: &mut UnixStream,
        mut buf: &mut [u8],
        stop: Option<&StopRx>,
        deadline: Instant,
    ) -> io::Result<()> {
        let fd = stream.as_raw_fd();
        while !buf.is_empty() {
            if stop.is_some_and(StopRx::is_stopped) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Native IPC cancelled",
                ));
            }
            match stream.read(buf) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Native IPC peer closed connection",
                    ));
                }
                Ok(n) => buf = &mut buf[n..],
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    poll_ready(fd, libc::POLLIN, stop, deadline)?;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn write_all_nb(
        stream: &mut UnixStream,
        mut buf: &[u8],
        stop: Option<&StopRx>,
        deadline: Instant,
    ) -> io::Result<()> {
        let fd = stream.as_raw_fd();
        while !buf.is_empty() {
            if stop.is_some_and(StopRx::is_stopped) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Native IPC cancelled",
                ));
            }
            match stream.write(buf) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "Native IPC write returned zero bytes",
                    ));
                }
                Ok(n) => buf = &buf[n..],
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    poll_ready(fd, libc::POLLOUT, stop, deadline)?;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    const MAX_UNIX_IPC_DIR_BYTES: usize = 56;

    fn unix_runtime_candidate(uid: u32) -> Option<PathBuf> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
        let runtime = PathBuf::from(runtime);
        if !runtime.is_absolute() {
            return None;
        }
        verify_unix_directory(&runtime, uid).ok()?;
        let candidate = runtime.join("captures-native");
        if candidate.as_os_str().len() > MAX_UNIX_IPC_DIR_BYTES {
            return None;
        }
        Some(candidate)
    }

    pub(crate) fn directory() -> io::Result<PathBuf> {
        use std::os::unix::fs::DirBuilderExt;

        let uid = rustix::process::geteuid().as_raw();
        let path = unix_runtime_candidate(uid)
            .unwrap_or_else(|| PathBuf::from(format!("/tmp/captures-native-{uid}")));
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        match builder.create(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        verify_unix_directory(&path, uid)?;
        Ok(path)
    }

    pub(super) fn verify_unix_directory(path: &Path, uid: u32) -> io::Result<()> {
        use std::os::unix::fs::MetadataExt;

        // symlink_metadata deliberately does not follow a final-component symlink.
        let metadata = std::fs::symlink_metadata(path)?;
        if !metadata.file_type().is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "IPC path is not a real directory",
            ));
        }
        if metadata.uid() != uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "IPC directory is owned by another user",
            ));
        }
        if metadata.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "IPC directory is accessible by group or other users",
            ));
        }
        Ok(())
    }
}

#[cfg(unix)]
pub(crate) use unix::{
    ClientStream, Endpoint, Listener, ServerConn, StopSignal, directory, stop_channel,
};

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{
        ffi::OsString,
        mem,
        os::windows::ffi::{OsStrExt, OsStringExt},
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, ERROR_BROKEN_PIPE, ERROR_INSUFFICIENT_BUFFER, ERROR_IO_PENDING,
            ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE,
            HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SDDL_REVISION_1,
            },
            GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
            TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, GetFileAttributesW,
            INVALID_FILE_ATTRIBUTES, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
        },
        System::{
            Com::CoTaskMemFree,
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
                PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
            },
            Threading::{
                CreateEventW, GetCurrentProcess, INFINITE, OpenProcessToken, ResetEvent, SetEvent,
                WaitForMultipleObjects,
            },
        },
        UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
    };

    #[derive(Clone, Debug)]
    pub(crate) struct Endpoint(Vec<u16>);

    impl Endpoint {
        pub(crate) fn new(_path: &Path, key: &str) -> Self {
            let wide: Vec<u16> = format!(r"\\.\pipe\captures-native-{key}")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            Self(wide)
        }
    }

    struct OwnedHandle(HANDLE);

    // SAFETY: Win32 event and pipe handles are kernel objects safe to move/share across threads.
    unsafe impl Send for OwnedHandle {}
    unsafe impl Sync for OwnedHandle {}

    impl OwnedHandle {
        fn raw(&self) -> HANDLE {
            self.0
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: owned kernel handle closed exactly once.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    fn create_manual_event() -> io::Result<OwnedHandle> {
        // SAFETY: standard unnamed manual-reset initially-unsignaled event.
        let handle = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(OwnedHandle(handle))
        }
    }

    pub(crate) struct StopSignal {
        stopped: Arc<AtomicBool>,
        event: Arc<OwnedHandle>,
    }

    pub(crate) struct StopRx {
        stopped: Arc<AtomicBool>,
        event: Arc<OwnedHandle>,
    }

    impl StopSignal {
        pub(crate) fn signal(&self) {
            self.stopped.store(true, Ordering::Release);
            // SAFETY: valid manual-reset event handle.
            unsafe { SetEvent(self.event.raw()) };
        }
    }

    impl StopRx {
        pub(crate) fn is_stopped(&self) -> bool {
            self.stopped.load(Ordering::Acquire)
        }

        fn raw_handle(&self) -> HANDLE {
            self.event.raw()
        }
    }

    pub(crate) fn stop_channel() -> io::Result<(StopSignal, StopRx)> {
        let event = Arc::new(create_manual_event()?);
        let stopped = Arc::new(AtomicBool::new(false));
        Ok((
            StopSignal {
                stopped: stopped.clone(),
                event: event.clone(),
            },
            StopRx { stopped, event },
        ))
    }

    pub(crate) struct Listener {
        pipe: OwnedHandle,
        io_event: OwnedHandle,
        stop: StopRx,
    }

    impl Listener {
        pub(crate) fn bind(endpoint: &Endpoint, stop: StopRx) -> io::Result<Self> {
            let sddl = protected_pipe_sddl(&current_user_sid_string()?);
            let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
            // SAFETY: NUL-terminated SDDL string; output `sd` is freed via `LocalFree` below.
            let converted = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut sd,
                    ptr::null_mut(),
                )
            };
            if converted == 0 {
                return Err(io::Error::last_os_error());
            }
            let attrs = SECURITY_ATTRIBUTES {
                nLength: mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            // SAFETY: valid NUL-terminated pipe name and live `SECURITY_ATTRIBUTES`.
            let handle = unsafe {
                CreateNamedPipeW(
                    endpoint.0.as_ptr(),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    1,
                    4096,
                    64 * 1024,
                    100,
                    &attrs,
                )
            };
            let last_error = io::Error::last_os_error();
            // SAFETY: `sd` was allocated by `ConvertStringSecurityDescriptorToSecurityDescriptorW`.
            unsafe { LocalFree(sd.cast()) };
            if handle == INVALID_HANDLE_VALUE {
                return Err(last_error);
            }
            let pipe = OwnedHandle(handle);
            let io_event = create_manual_event()?;
            Ok(Self {
                pipe,
                io_event,
                stop,
            })
        }

        /// Block in the kernel until a client connects or `stop` is signaled.
        pub(crate) fn accept(&mut self) -> io::Result<Option<ServerConn<'_>>> {
            if self.stop.is_stopped() {
                return Ok(None);
            }
            // SAFETY: valid manual-reset event handle.
            unsafe { ResetEvent(self.io_event.raw()) };
            let mut ov = OVERLAPPED {
                hEvent: self.io_event.raw(),
                ..Default::default()
            };
            // SAFETY: valid overlapped server pipe handle and pinned stack `OVERLAPPED`
            // that outlives the I/O (awaited or cancelled before returning).
            let connected = unsafe { ConnectNamedPipe(self.pipe.raw(), &mut ov) };
            if connected == 0 {
                let err = io::Error::last_os_error();
                let code = err.raw_os_error().map(|c| c as u32);
                if code == Some(ERROR_PIPE_CONNECTED) {
                    // Client connected between DisconnectNamedPipe and ConnectNamedPipe.
                } else if code == Some(ERROR_IO_PENDING) {
                    let handles = [self.stop.raw_handle(), self.io_event.raw()];
                    // SAFETY: valid 2-element handle array; blocks with zero CPU wakeups.
                    let wait = unsafe {
                        WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE)
                    };
                    if wait == WAIT_OBJECT_0 {
                        cancel_overlapped(self.pipe.raw(), &ov);
                        return Ok(None);
                    }
                    if wait != WAIT_OBJECT_0 + 1 {
                        cancel_overlapped(self.pipe.raw(), &ov);
                        return Err(io::Error::last_os_error());
                    }
                    let mut transferred = 0_u32;
                    // SAFETY: overlapped connect completed; verify its final result.
                    if unsafe { GetOverlappedResult(self.pipe.raw(), &ov, &mut transferred, 0) }
                        == 0
                    {
                        if self.stop.is_stopped() {
                            return Ok(None);
                        }
                        return Err(io::Error::last_os_error());
                    }
                } else {
                    return Err(err);
                }
            }
            Ok(Some(ServerConn {
                pipe: self.pipe.raw(),
                io_event: self.io_event.raw(),
                stop: &self.stop,
            }))
        }
    }

    /// Connected server pipe instance. Drops cleanly via `DisconnectNamedPipe`
    /// without `FlushFileBuffers`, so a stalled peer or shutdown never blocks
    /// or retains the endpoint handle.
    pub(crate) struct ServerConn<'a> {
        pipe: HANDLE,
        io_event: HANDLE,
        stop: &'a StopRx,
    }

    impl Drop for ServerConn<'_> {
        fn drop(&mut self) {
            // SAFETY: disconnects the server end immediately without flushing unread bytes.
            unsafe { DisconnectNamedPipe(self.pipe) };
        }
    }

    impl ServerConn<'_> {
        pub(crate) fn read_exact_until(
            &mut self,
            buf: &mut [u8],
            deadline: Instant,
        ) -> io::Result<()> {
            read_exact_overlapped(self.pipe, self.io_event, Some(self.stop), buf, deadline)
        }

        pub(crate) fn write_all_until(&mut self, buf: &[u8], deadline: Instant) -> io::Result<()> {
            write_all_overlapped(self.pipe, self.io_event, Some(self.stop), buf, deadline)
        }

        /// Named-pipe disconnect/close discards unread bytes. Keep the reply
        /// alive until the peer closes, bounded by the exchange deadline and
        /// server shutdown.
        pub(crate) fn finish_ack(&mut self, deadline: Instant) {
            let mut byte = [0_u8; 1];
            let _ = read_some_overlapped(
                self.pipe,
                self.io_event,
                Some(self.stop),
                &mut byte,
                deadline,
            );
        }
    }

    pub(crate) struct ClientStream {
        pipe: OwnedHandle,
        io_event: OwnedHandle,
    }

    impl ClientStream {
        pub(crate) fn connect(endpoint: &Endpoint, timeout: Duration) -> io::Result<Self> {
            let deadline = Instant::now() + timeout;
            loop {
                // SAFETY: valid NUL-terminated pipe name.
                let handle = unsafe {
                    CreateFileW(
                        endpoint.0.as_ptr(),
                        GENERIC_READ | GENERIC_WRITE,
                        0,
                        ptr::null(),
                        OPEN_EXISTING,
                        FILE_FLAG_OVERLAPPED,
                        ptr::null_mut(),
                    )
                };
                if handle != INVALID_HANDLE_VALUE {
                    let pipe = OwnedHandle(handle);
                    let io_event = create_manual_event()?;
                    return Ok(Self { pipe, io_event });
                }
                let err = io::Error::last_os_error();
                if err.raw_os_error().map(|c| c as u32) != Some(ERROR_PIPE_BUSY) {
                    return Err(err);
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Native IPC pipe connect timed out",
                    ));
                }
                let wait_ms = remaining.as_millis().clamp(1, (INFINITE - 1) as u128) as u32;
                // SAFETY: valid NUL-terminated pipe name.
                if unsafe { WaitNamedPipeW(endpoint.0.as_ptr(), wait_ms) } == 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }

        pub(crate) fn read_exact_until(
            &mut self,
            buf: &mut [u8],
            deadline: Instant,
        ) -> io::Result<()> {
            read_exact_overlapped(self.pipe.raw(), self.io_event.raw(), None, buf, deadline)
        }

        pub(crate) fn write_all_until(&mut self, buf: &[u8], deadline: Instant) -> io::Result<()> {
            write_all_overlapped(self.pipe.raw(), self.io_event.raw(), None, buf, deadline)
        }

        #[cfg(test)]
        pub(crate) fn raw_handle(&self) -> HANDLE {
            self.pipe.raw()
        }
    }

    fn cancel_overlapped(handle: HANDLE, ov: &OVERLAPPED) {
        let mut transferred = 0_u32;
        // SAFETY: cancel pending I/O on `handle` for `ov` and wait until the
        // kernel releases `ov` before returning from the caller's stack frame.
        unsafe {
            let _ = CancelIoEx(handle, ov);
            let _ = GetOverlappedResult(handle, ov, &mut transferred, 1);
        }
    }

    fn wait_overlapped(
        handle: HANDLE,
        ov: &OVERLAPPED,
        io_event: HANDLE,
        stop: Option<&StopRx>,
        deadline: Instant,
    ) -> io::Result<u32> {
        if stop.is_some_and(StopRx::is_stopped) {
            cancel_overlapped(handle, ov);
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Native IPC cancelled",
            ));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            cancel_overlapped(handle, ov);
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Native IPC exchange timed out",
            ));
        }
        let timeout_ms = remaining.as_millis().clamp(1, (INFINITE - 1) as u128) as u32;
        let (handles, count, io_index) = match stop {
            Some(stop) => ([stop.raw_handle(), io_event], 2_u32, WAIT_OBJECT_0 + 1),
            None => ([io_event, ptr::null_mut()], 1_u32, WAIT_OBJECT_0),
        };
        // SAFETY: `handles[..count]` are valid event handles.
        let wait = unsafe { WaitForMultipleObjects(count, handles.as_ptr(), 0, timeout_ms) };
        if wait == io_index {
            let mut transferred = 0_u32;
            // SAFETY: overlapped operation signaled `io_event`; fetch result.
            if unsafe { GetOverlappedResult(handle, ov, &mut transferred, 0) } != 0 {
                return Ok(transferred);
            }
            return Err(io::Error::last_os_error());
        }
        cancel_overlapped(handle, ov);
        if stop.is_some() && wait == WAIT_OBJECT_0 {
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Native IPC cancelled",
            ))
        } else if wait == WAIT_TIMEOUT {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Native IPC exchange timed out",
            ))
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn read_some_overlapped(
        handle: HANDLE,
        io_event: HANDLE,
        stop: Option<&StopRx>,
        buf: &mut [u8],
        deadline: Instant,
    ) -> io::Result<usize> {
        if stop.is_some_and(StopRx::is_stopped) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Native IPC cancelled",
            ));
        }
        // SAFETY: valid manual-reset event handle.
        unsafe { ResetEvent(io_event) };
        let mut ov = OVERLAPPED {
            hEvent: io_event,
            ..Default::default()
        };
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        // SAFETY: `buf` and `ov` stay live until `GetOverlappedResult` completes or cancels.
        let ok = unsafe { ReadFile(handle, buf.as_mut_ptr(), len, ptr::null_mut(), &mut ov) };
        let transferred = if ok != 0 {
            let mut n = 0_u32;
            // SAFETY: synchronous completion on overlapped handle; read exact byte count.
            if unsafe { GetOverlappedResult(handle, &ov, &mut n, 1) } != 0 {
                Ok(n)
            } else {
                Err(io::Error::last_os_error())
            }
        } else {
            let err = io::Error::last_os_error();
            if err.raw_os_error().map(|c| c as u32) == Some(ERROR_IO_PENDING) {
                wait_overlapped(handle, &ov, io_event, stop, deadline)
            } else {
                Err(err)
            }
        };
        match transferred {
            Ok(n) => Ok(n as usize),
            Err(err)
                if matches!(
                    err.raw_os_error().map(|c| c as u32),
                    Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA)
                ) =>
            {
                Ok(0)
            }
            Err(err) => Err(err),
        }
    }

    fn read_exact_overlapped(
        handle: HANDLE,
        io_event: HANDLE,
        stop: Option<&StopRx>,
        mut buf: &mut [u8],
        deadline: Instant,
    ) -> io::Result<()> {
        while !buf.is_empty() {
            let n = read_some_overlapped(handle, io_event, stop, buf, deadline)?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Native IPC peer closed connection",
                ));
            }
            buf = &mut buf[n..];
        }
        Ok(())
    }

    fn write_all_overlapped(
        handle: HANDLE,
        io_event: HANDLE,
        stop: Option<&StopRx>,
        mut buf: &[u8],
        deadline: Instant,
    ) -> io::Result<()> {
        while !buf.is_empty() {
            if stop.is_some_and(StopRx::is_stopped) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Native IPC cancelled",
                ));
            }
            // SAFETY: valid manual-reset event handle.
            unsafe { ResetEvent(io_event) };
            let mut ov = OVERLAPPED {
                hEvent: io_event,
                ..Default::default()
            };
            let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
            // SAFETY: `buf` and `ov` stay live until `GetOverlappedResult` completes or cancels.
            let ok = unsafe { WriteFile(handle, buf.as_ptr(), len, ptr::null_mut(), &mut ov) };
            let n = if ok != 0 {
                let mut written = 0_u32;
                // SAFETY: synchronous completion on overlapped handle; read exact byte count.
                if unsafe { GetOverlappedResult(handle, &ov, &mut written, 1) } != 0 {
                    written as usize
                } else {
                    return Err(io::Error::last_os_error());
                }
            } else {
                let err = io::Error::last_os_error();
                if err.raw_os_error().map(|c| c as u32) == Some(ERROR_IO_PENDING) {
                    wait_overlapped(handle, &ov, io_event, stop, deadline)? as usize
                } else {
                    return Err(err);
                }
            };
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "Native IPC write returned zero bytes",
                ));
            }
            buf = &buf[n..];
        }
        Ok(())
    }

    pub(crate) fn directory() -> io::Result<PathBuf> {
        let mut raw = ptr::null_mut();
        // SAFETY: valid known-folder ID and writable output; successful output is
        // NUL-terminated and allocated by the COM task allocator.
        let result =
            unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, ptr::null_mut(), &mut raw) };
        if result < 0 {
            return Err(io::Error::from_raw_os_error(result));
        }
        // SAFETY: successful SHGetKnownFolderPath output; copy before freeing with
        // its specified allocator (not LocalFree, which is used for the SID below).
        let local_app_data = unsafe {
            let length = (0..).take_while(|&index| *raw.add(index) != 0).count();
            let path = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(raw, length)));
            CoTaskMemFree(raw.cast());
            path
        };

        let application = local_app_data.join("Captures Native");
        create_and_verify_windows_directory(&application)?;
        let ipc = application.join("ipc");
        create_and_verify_windows_directory(&ipc)?;
        Ok(ipc)
    }

    fn create_and_verify_windows_directory(path: &Path) -> io::Result<()> {
        match std::fs::create_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: owned NUL-terminated path remains readable for the call.
        let attributes = unsafe { GetFileAttributesW(wide.as_ptr()) };
        if attributes == INVALID_FILE_ATTRIBUTES {
            return Err(io::Error::last_os_error());
        }
        if attributes & FILE_ATTRIBUTE_DIRECTORY == 0
            || attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "IPC path is not a real directory",
            ));
        }
        Ok(())
    }

    pub(super) fn protected_pipe_sddl(sid: &str) -> Vec<u16> {
        // D:P makes the DACL protected, and the sole ACE grants the token user full access.
        // This intentionally does not use a null/default DACL.
        format!("D:P(A;;GA;;;{sid})")
            .encode_utf16()
            .chain(Some(0))
            .collect()
    }

    fn current_user_sid_string() -> io::Result<String> {
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: process pseudo-handle is valid; output is writable. The successful
        // token is closed below after every path through the fallible closure.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }

        let result = (|| {
            let mut bytes = 0;
            // SAFETY: standard size-query call with an open token and writable size.
            let first =
                unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut bytes) };
            if first != 0
                || io::Error::last_os_error().raw_os_error()
                    != Some(ERROR_INSUFFICIENT_BUFFER.cast_signed())
            {
                return Err(io::Error::last_os_error());
            }

            // A usize backing allocation gives TOKEN_USER its required pointer alignment.
            let words = usize::try_from(bytes)
                .ok()
                .and_then(|size| size.checked_add(mem::size_of::<usize>() - 1))
                .map(|size| size / mem::size_of::<usize>())
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid token size"))?;
            let mut storage = vec![0_usize; words];
            // SAFETY: aligned allocation contains at least the returned byte count.
            if unsafe {
                GetTokenInformation(
                    token,
                    TokenUser,
                    storage.as_mut_ptr().cast(),
                    bytes,
                    &mut bytes,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: successful TokenUser query initialized TOKEN_USER and its SID
            // in the still-live aligned allocation.
            let token_user = unsafe { &*storage.as_ptr().cast::<TOKEN_USER>() };

            let mut raw_sid = ptr::null_mut();
            // SAFETY: valid SID from TokenUser; output is writable.
            if unsafe { ConvertSidToStringSidW(token_user.User.Sid, &mut raw_sid) } == 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: successful conversion returns a NUL-terminated LocalAlloc string.
            let sid = unsafe {
                let length = (0..).take_while(|&index| *raw_sid.add(index) != 0).count();
                let value = String::from_utf16(std::slice::from_raw_parts(raw_sid, length))
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
                LocalFree(raw_sid.cast());
                value
            }?;
            Ok(sid)
        })();
        // SAFETY: successful OpenProcessToken handle, closed exactly once.
        unsafe { CloseHandle(token) };
        result
    }
}

#[cfg(windows)]
pub(crate) use windows::{
    ClientStream, Endpoint, Listener, ServerConn, StopSignal, directory, stop_channel,
};

#[cfg(all(test, unix))]
mod tests {
    use super::unix::verify_unix_directory;
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("private");
        fs::create_dir(&path).unwrap();
        (directory, path)
    }

    #[test]
    fn accepts_private_owned_directory() {
        use std::os::unix::fs::MetadataExt;
        let (_directory, path) = fixture();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let uid = fs::symlink_metadata(&path).unwrap().uid();
        assert!(verify_unix_directory(&path, uid).is_ok());
        fs::remove_dir(path).unwrap();
    }

    #[test]
    fn rejects_accessible_non_directory_and_symlink_fixtures() {
        use std::os::unix::fs::{MetadataExt, symlink};
        let (_directory, path) = fixture();
        let uid = fs::symlink_metadata(&path).unwrap().uid();

        fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
        assert!(verify_unix_directory(&path, uid).is_err());
        fs::remove_dir(&path).unwrap();

        fs::write(&path, b"not a directory").unwrap();
        assert!(verify_unix_directory(&path, uid).is_err());
        fs::remove_file(&path).unwrap();

        let (_target_directory, target) = fixture();
        symlink(&target, &path).unwrap();
        assert!(verify_unix_directory(&path, uid).is_err());
        fs::remove_file(path).unwrap();
        fs::remove_dir(target).unwrap();
    }

    #[test]
    fn rejects_wrong_owner_identity() {
        use std::os::unix::fs::MetadataExt;
        let (_directory, path) = fixture();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let uid = fs::symlink_metadata(&path).unwrap().uid();
        assert!(verify_unix_directory(&path, uid.wrapping_add(1)).is_err());
        fs::remove_dir(path).unwrap();
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    #[test]
    fn pipe_sddl_has_one_user_ace_and_a_protected_dacl() {
        let sddl = super::windows::protected_pipe_sddl("S-1-5-21-1-2-3-1001");
        assert_eq!(sddl.last(), Some(&0));
        let text = String::from_utf16(&sddl[..sddl.len() - 1]).unwrap();
        assert_eq!(text, "D:P(A;;GA;;;S-1-5-21-1-2-3-1001)");
    }
}
