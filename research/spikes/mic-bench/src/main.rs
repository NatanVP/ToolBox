// Adaptado de pipewire-rs, https://gitlab.freedesktop.org/pipewire/pipewire-rs,
// commit 03301bc734c9f1d3fb7a064c072458ad00245133, MIT (LICENSE ao lado).
// Spike: apenas RMS em memória e instante do primeiro bloco, nunca PCM na saída.
use pipewire as pw;
use pw::{properties::properties, spa};
use spa::pod::Pod;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let start = std::time::Instant::now();
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let stream = pw::stream::StreamBox::new(
        &core,
        "toolbox-mic-bench",
        properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Music",
            "node.latency" => "480/16000",
        },
    )?;
    let _listener = stream
        .add_local_listener_with_user_data((false, 0.0f32, 0usize))
        .process(move |stream, first| {
            if let Some(mut buffer) = stream.dequeue_buffer() {
                let datas = buffer.datas_mut();
                if let Some(data) = datas.first_mut() {
                    let offset = data.chunk().offset() as usize;
                    let size = data.chunk().size() as usize;
                    if let Some(bytes) = data.data().and_then(|b| b.get(offset..offset + size)) {
                        for pair in bytes.as_chunks::<2>().0 {
                            let value = f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0;
                            first.1 += value * value;
                            first.2 += 1;
                            if first.2 == 480 {
                                std::hint::black_box((first.1 / 480.0).sqrt());
                                if !first.0 {
                                    println!(
                                        "first_ms={:.3}",
                                        start.elapsed().as_secs_f64() * 1000.0
                                    );
                                    first.0 = true;
                                }
                                first.1 = 0.0;
                                first.2 = 0;
                            }
                        }
                    }
                }
            }
        })
        .register()?;
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::S16LE);
    info.set_rate(16000);
    info.set_channels(1);
    let obj = spa::pod::Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    };
    let values = spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(obj),
    )?
    .0
    .into_inner();
    let mut params = [Pod::from_bytes(&values).ok_or("pod inválido")?];
    stream.connect(
        spa::utils::Direction::Input,
        None,
        pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
        &mut params,
    )?;
    mainloop.run();
    Ok(())
}
