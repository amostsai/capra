// Keep the Windows mixer topology available to hardware-free regression tests.
pub(super) fn clocked(source: &str, name: &str) -> String {
    format!("audiotestsrc is-live=true wave=silence ! audio/x-raw,format=F32LE,rate=48000,channels=2 ! queue ! {name}. {source} ! audioconvert ! audioresample ! audio/x-raw,format=F32LE,rate=48000,channels=2 ! queue ! {name}. audiomixer name={name} ignore-inactive-pads=true")
}
