//! Injected only into the VM fixture build. No Session or broker.
use apsis_shadow::{
    broker::Role,
    ipc::{Peer, Pins, Remote},
    supervisor::{Permit, Pin},
};
use nix::unistd::{getegid, geteuid, getgroups};
use std::{
    env,
    io::{self, Read, Write},
    os::{
        linux::net::SocketAddrExt,
        unix::{
            net::{SocketAddr, UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::time::Instant;

const CONTROL: u32 = 30001;
const ROLES: [(u32, Role); 2] = [(30002, Role::Coordinator), (30003, Role::Reader)];
const CASES: usize = 5;

fn start(id: u32, role: usize) -> Child {
    Command::new(env::current_exe().unwrap())
        .arg(role.to_string())
        .env_clear()
        .gid(id)
        .uid(id)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

// The launcher creates no sockets. Child handles pin unreaped PIDs; the
// listener must be ready before the controller receives its independent pin.
fn launch() {
    assert!(geteuid().is_root());
    for (i, (id, _)) in ROLES.iter().enumerate() {
        let mut server = start(*id, i);
        let mut control = start(CONTROL, i);
        writeln!(server.stdin.take().unwrap(), "{}", control.id()).unwrap();
        let mut events = server.stdout.take().unwrap();
        let mut input = control.stdin.take().unwrap();
        let mut ready = [0];
        events.read_exact(&mut ready).unwrap();
        assert_eq!(ready, [1]);
        writeln!(input, "{}", server.id()).unwrap();
        // Require peer-observed EOF before the next case or controller exit.
        for _ in 0..CASES {
            events.read_exact(&mut ready).unwrap();
            assert_eq!(ready, [2]);
            input.write_all(&ready).unwrap();
        }
        assert!(control.wait().unwrap().success());
        assert!(server.wait().unwrap().success());
    }
}

fn listen(addr: &SocketAddr, peer: Peer) {
    let listener = UnixListener::bind_addr(addr).unwrap();
    io::stdout().write_all(&[1]).unwrap();
    io::stdout().flush().unwrap();
    for _ in 0..CASES {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_nonblocking(true).unwrap();
        let stream = tokio::net::UnixStream::from_std(socket).unwrap();
        let cred = stream.peer_cred().unwrap();
        assert_eq!(
            (cred.pid(), cred.uid(), cred.gid()),
            (Some(peer.pid), peer.uid, peer.gid)
        );
        socket = stream.into_std().unwrap();
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        // Both explicit drop and failed admission must close without traffic.
        assert_eq!(socket.read(&mut [0]).unwrap(), 0);
        io::stdout().write_all(&[2]).unwrap();
        io::stdout().flush().unwrap();
    }
}

fn check(addr: &SocketAddr, peer: Peer, role: Role) {
    // Deliberately inert: bind does not authorize or validate the script.
    let pin = Pin {
        device: 1,
        inode: 2,
    };
    let permit = Permit {
        role,
        epoch: 1,
        client_id: 3,
        manifest: [4; 32],
        reference: "fixture",
        starts_s: 1,
        expires_s: 10,
        revoked: false,
        record: pin,
        service: pin,
        children: pin,
    };
    let mut random = std::fs::File::open("/dev/urandom").unwrap();
    for case in 0..CASES {
        let socket = UnixStream::connect_addr(addr).unwrap();
        socket.set_nonblocking(true).unwrap();
        let mut channel = [0; 32];
        random.read_exact(&mut channel).unwrap();
        let mut pins = Pins {
            peer,
            channel,
            permit,
            case: "case",
            body: b"fixture",
        };
        let mut deadline = Instant::now() + Duration::from_secs(5);
        match case {
            0 => (),
            1 => pins.peer.pid += 1,
            2 => pins.peer.uid += 1,
            3 => pins.peer.gid += 1,
            4 => deadline = Instant::now(),
            _ => unreachable!(),
        }
        let remote = Remote::bind(socket, pins, deadline);
        assert_eq!(remote.is_some(), case == 0, "bind case {case}");
        drop(remote);
        let mut ack = [0];
        io::stdin().read_exact(&mut ack).unwrap();
        assert_eq!(ack, [2]);
    }
}

fn main() {
    let Some(index) = env::args().nth(1) else {
        return launch();
    };
    let (id, role) = ROLES[index.parse::<usize>().unwrap()];
    let uid = geteuid().as_raw();
    assert_eq!(getegid().as_raw(), uid);
    assert_eq!(getgroups().unwrap(), [] as [nix::unistd::Gid; 0]);
    let other = if uid == CONTROL {
        id
    } else {
        assert_eq!(uid, id);
        CONTROL
    };
    let mut line = String::new();
    io::stdin().read_line(&mut line).unwrap();
    let peer = Peer {
        pid: line.trim().parse().unwrap(),
        uid: other,
        gid: other,
    };
    let addr = SocketAddr::from_abstract_name(format!("shadow-{id}")).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    if uid == CONTROL {
        check(&addr, peer, role);
    } else {
        listen(&addr, peer);
    }
}
