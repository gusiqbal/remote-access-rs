use anyhow::{Context, Result};
use bytes::BytesMut;
use quinn::{Connection, Endpoint, RecvStream, SendStream};
use ra_protocol::{decode_message, encode_message, Message};
use std::net::SocketAddr;
use std::sync::Arc;
use tracing::{debug, info};

/// A bidirectional QUIC connection that sends/receives protocol Messages.
pub struct Transport {
    connection: Connection,
    send: SendStream,
    recv: RecvStream,
    read_buf: BytesMut,
}

impl Transport {
    /// Open a bidirectional stream on an existing connection.
    pub async fn from_connection(connection: Connection) -> Result<Self> {
        let (send, recv) = connection
            .open_bi()
            .await
            .context("failed to open bidirectional stream")?;
        Ok(Self {
            connection,
            send,
            recv,
            read_buf: BytesMut::with_capacity(64 * 1024),
        })
    }

    /// Accept a bidirectional stream on a server-side connection.
    pub async fn accept_stream(connection: Connection) -> Result<Self> {
        let (send, recv) = connection
            .accept_bi()
            .await
            .context("failed to accept bidirectional stream")?;
        Ok(Self {
            connection,
            send,
            recv,
            read_buf: BytesMut::with_capacity(64 * 1024),
        })
    }

    pub fn remote_address(&self) -> SocketAddr {
        self.connection.remote_address()
    }

    pub async fn send(&mut self, msg: &Message) -> Result<()> {
        let data = encode_message(msg)?;
        self.send
            .write_all(&data)
            .await
            .context("failed to write message")?;
        Ok(())
    }

    pub async fn recv(&mut self) -> Result<Option<Message>> {
        loop {
            if let Some(msg) = decode_message(&mut self.read_buf)? {
                return Ok(Some(msg));
            }
            let mut tmp = [0u8; 32 * 1024];
            match self.recv.read(&mut tmp).await? {
                Some(n) => {
                    self.read_buf.extend_from_slice(&tmp[..n]);
                }
                None => return Ok(None),
            }
        }
    }

    /// Split into independent send/recv halves for concurrent use.
    pub fn split(self) -> (TransportSender, TransportReceiver) {
        (
            TransportSender { send: self.send },
            TransportReceiver { recv: self.recv, read_buf: self.read_buf },
        )
    }

    /// Open an additional unidirectional stream for bulk data (video frames).
    pub async fn open_data_stream(&self) -> Result<SendStream> {
        let send = self.connection.open_uni().await?;
        Ok(send)
    }

    /// Accept a unidirectional data stream.
    pub async fn accept_data_stream(&self) -> Result<RecvStream> {
        let recv = self.connection.accept_uni().await?;
        Ok(recv)
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }
}

/// Listen for incoming QUIC connections.
pub async fn listen(addr: SocketAddr) -> Result<Endpoint> {
    let (certs, key) = crate::tls::generate_self_signed()?;
    let server_config = crate::tls::server_tls_config(certs, key)?;
    let server_config = quinn::ServerConfig::with_crypto(Arc::new(
        quinn::crypto::rustls::QuicServerConfig::try_from(server_config)?,
    ));
    let endpoint = Endpoint::server(server_config, addr)?;
    info!("Listening on {}", addr);
    Ok(endpoint)
}

pub struct TransportSender {
    send: SendStream,
}

impl TransportSender {
    pub async fn send(&mut self, msg: &Message) -> Result<()> {
        let data = encode_message(msg)?;
        self.send.write_all(&data).await.context("failed to write message")?;
        Ok(())
    }
}

pub struct TransportReceiver {
    recv: RecvStream,
    read_buf: BytesMut,
}

impl TransportReceiver {
    pub async fn recv(&mut self) -> Result<Option<Message>> {
        loop {
            if let Some(msg) = decode_message(&mut self.read_buf)? {
                return Ok(Some(msg));
            }
            let mut tmp = [0u8; 32 * 1024];
            match self.recv.read(&mut tmp).await? {
                Some(n) => {
                    self.read_buf.extend_from_slice(&tmp[..n]);
                }
                None => return Ok(None),
            }
        }
    }
}

/// Connect to a remote QUIC endpoint.
pub async fn connect(addr: SocketAddr) -> Result<Connection> {
    let client_config = crate::tls::client_tls_config()?;
    let client_config = quinn::ClientConfig::new(Arc::new(
        quinn::crypto::rustls::QuicClientConfig::try_from(client_config)?,
    ));
    let mut endpoint = Endpoint::client("0.0.0.0:0".parse()?)?;
    endpoint.set_default_client_config(client_config);
    let connection = endpoint
        .connect(addr, "remote-access")?
        .await
        .context("failed to connect")?;
    debug!("Connected to {}", addr);
    Ok(connection)
}
