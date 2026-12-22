//! The emulator's screenshot stream, which writes frames to shared memory.

use std::fs::File;
use std::sync::Arc;

use anyhow::Result;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::emulator::Client;
use crate::emulator::proto::{
    Image, ImageFormat, ImageTransport, image_format::ImgFormat, image_transport::TransportChannel,
};
use crate::terminal::Shm;

/// A frame announcement, tagged with the generation of the stream it is from.
pub type FrameMsg = (u64, Result<Image, tonic::Status>);

/// A running stream with its own memory region. Dropping it ends the stream.
pub struct Stream {
    pub region: Arc<File>,
    pub capacity: u64,
    pub generation: u64,
    task: JoinHandle<()>,
    _shm: Shm,
}

impl Stream {
    /// Have the emulator scale its screen to fit `width`x`height` pixels.
    pub fn open(
        mut client: Client,
        (width, height): (u32, u32),
        generation: u64,
        frames: mpsc::Sender<FrameMsg>,
    ) -> Result<Self> {
        let capacity = width as u64 * height as u64 * 4;
        let shm = Shm::create(capacity)?;
        let format = ImageFormat {
            format: ImgFormat::Rgba8888 as i32,
            width,
            height,
            transport: Some(ImageTransport {
                channel: TransportChannel::Mmap as i32,
                handle: format!("file://{}", shm.path().display()),
            }),
            ..Default::default()
        };
        let region = Arc::new(shm.file.try_clone()?);
        let task = tokio::spawn(async move {
            let mut stream = match client.stream_screenshot(format).await {
                Ok(r) => r.into_inner(),
                Err(e) => return drop(frames.send((generation, Err(e))).await),
            };
            loop {
                let msg = match stream.message().await {
                    Ok(Some(image)) => Ok(image),
                    Ok(None) => Err(tonic::Status::unavailable("stream ended")),
                    Err(e) => Err(e),
                };
                let end = msg.is_err();
                if frames.send((generation, msg)).await.is_err() || end {
                    return;
                }
            }
        });
        Ok(Self { region, capacity, generation, task, _shm: shm })
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.task.abort();
    }
}
