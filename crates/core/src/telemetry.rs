//! Client for the game's local telemetry stream.
//!
//! Facts relied on (`SOURCES.md`, "Telemetry stream: how to reach it" and
//! "message layout"): plaintext gRPC on `127.0.0.1:2942`, server-streaming
//! method `/sc.game.telemetry.v1.GameTelemetryService/TelemetryStream` called
//! with an empty request, protobuf frames at about 13-16 per second. No schema
//! is used: frames are read as raw bytes and flattened by [`crate::wire`].

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bytes::{Buf, Bytes};
use tonic::Status;
use tonic::codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder};
use tonic::codegen::http::uri::PathAndQuery;
use tonic::transport::{Channel, Endpoint};

use crate::wire::{Leaf, WireError, flatten};

pub const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:2942";
pub const STREAM_METHOD: &str = "/sc.game.telemetry.v1.GameTelemetryService/TelemetryStream";

#[derive(Debug, thiserror::Error)]
pub enum TelemetryError {
    #[error("cannot reach the telemetry server: {0}")]
    Connect(#[from] tonic::transport::Error),
    #[error("telemetry stream status: {0}")]
    Status(#[from] Status),
    #[error("bad frame: {0}")]
    Frame(#[from] WireError),
}

/// One decoded frame.
#[derive(Debug, Clone)]
pub struct Frame {
    pub received: Instant,
    pub raw: Bytes,
    pub leaves: BTreeMap<String, Leaf>,
}

impl Frame {
    pub fn decode(raw: Bytes) -> Result<Self, WireError> {
        let leaves = flatten(&raw)?;
        Ok(Self { received: Instant::now(), raw, leaves })
    }
}

/// Passes request and response bytes through unchanged.
#[derive(Debug, Clone, Default)]
struct RawCodec;

#[derive(Debug, Clone, Default)]
struct RawEncoder;

#[derive(Debug, Clone, Default)]
struct RawDecoder;

impl Encoder for RawEncoder {
    type Item = ();
    type Error = Status;
    fn encode(&mut self, _item: (), _dst: &mut EncodeBuf<'_>) -> Result<(), Status> {
        Ok(()) // the request message is empty
    }
}

impl Decoder for RawDecoder {
    type Item = Bytes;
    type Error = Status;
    fn decode(&mut self, src: &mut DecodeBuf<'_>) -> Result<Option<Bytes>, Status> {
        let n = src.remaining();
        Ok(Some(src.copy_to_bytes(n)))
    }
}

impl Codec for RawCodec {
    type Encode = ();
    type Decode = Bytes;
    type Encoder = RawEncoder;
    type Decoder = RawDecoder;
    fn encoder(&mut self) -> RawEncoder {
        RawEncoder
    }
    fn decoder(&mut self) -> RawDecoder {
        RawDecoder
    }
}

/// An open telemetry stream.
pub struct TelemetryStream {
    inner: tonic::Streaming<Bytes>,
}

/// Connect and start the stream. `endpoint` is normally [`DEFAULT_ENDPOINT`].
pub async fn open(endpoint: &str, connect_timeout: Duration) -> Result<TelemetryStream, TelemetryError> {
    let channel: Channel = Endpoint::from_shared(endpoint.to_owned())
        .map_err(TelemetryError::Connect)?
        .connect_timeout(connect_timeout)
        .connect()
        .await?;
    let mut grpc = tonic::client::Grpc::new(channel);
    grpc.ready().await.map_err(|e| Status::unavailable(e.to_string()))?;
    let path = PathAndQuery::from_static(STREAM_METHOD);
    let resp = grpc.server_streaming(tonic::Request::new(()), path, RawCodec).await?;
    Ok(TelemetryStream { inner: resp.into_inner() })
}

impl TelemetryStream {
    /// The next frame; `Ok(None)` when the server ends the stream.
    pub async fn next_frame(&mut self) -> Result<Option<Frame>, TelemetryError> {
        match self.inner.message().await? {
            Some(raw) => Ok(Some(Frame::decode(raw)?)),
            None => Ok(None),
        }
    }
}
