use anyhow::Result;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::info;

/// Relay server for internet connections when direct P2P is not possible.
/// Pairs devices by ID and forwards traffic between them.
pub struct RelayServer {
    connections: Arc<Mutex<HashMap<String, SocketAddr>>>,
}

impl RelayServer {
    pub fn new() -> Self {
        Self {
            connections: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn run(&self, port: u16) -> Result<()> {
        let addr: SocketAddr = format!("0.0.0.0:{}", port).parse()?;
        let endpoint = ra_network::listen(addr).await?;
        info!("Relay server listening on {}", addr);

        while let Some(incoming) = endpoint.accept().await {
            let connections = self.connections.clone();
            tokio::spawn(async move {
                match incoming.await {
                    Ok(conn) => {
                        let remote = conn.remote_address();
                        info!("Relay: new connection from {}", remote);
                        // ponytail: relay logic — register device, match pairs, forward.
                        // Full relay is a separate deployment concern; for LAN the host/client connect directly.
                        if let Ok(mut transport) = ra_network::Transport::accept_stream(conn).await {
                            if let Ok(Some(msg)) = transport.recv().await {
                                if let ra_protocol::Message::Hello(hello) = msg {
                                    let mut conns = connections.lock().await;
                                    conns.insert(hello.device_id, remote);
                                    info!("Relay: registered device {} at {}", hello.device_name, remote);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        tracing::warn!("Relay: connection failed: {}", e);
                    }
                }
            });
        }
        Ok(())
    }

    /// Look up a registered device's address.
    pub async fn lookup(&self, device_id: &str) -> Option<SocketAddr> {
        self.connections.lock().await.get(device_id).copied()
    }
}

impl Default for RelayServer {
    fn default() -> Self {
        Self::new()
    }
}
