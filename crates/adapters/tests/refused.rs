//! The address of an unreachable peer: refused, and never handed to another listener.

#[path = "refused/mod.rs"]
pub mod refused;

use std::future::Future;
use std::net::SocketAddr;

use tokio::net::{TcpListener, TcpStream};

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[test]
fn a_connection_to_the_reserved_address_is_refused() {
    let address = refused::address();
    assert!(block_on(TcpStream::connect(address)).is_err());
}

#[test]
fn no_listener_can_take_the_reserved_port() {
    let address: SocketAddr = refused::address().parse().unwrap();
    assert!(block_on(TcpListener::bind(address)).is_err());
}

#[test]
fn every_reserved_address_is_its_own_port() {
    assert_ne!(refused::address(), refused::address());
}
