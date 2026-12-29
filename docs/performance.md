# Profiling the sandbox renderer

Build Encore with `cargo build --release --features profile-sandbox --bin tvos-encore`.
Run the resulting binary from a fresh empty directory with
`--headless --profile-sandbox`. For GPU measurements set `ENCORE_NODE` to
the render node offered by the system, for example `/dev/dri/renderD128`.
Omit it for software. Check the renderer in the log.

This runs the sandbox event loop and the Home demo with an in-process
stand-in for Matte. It creates local sockets, uses local storage in the
working directory and never starts Soloist. The stand-in accepts commits,
discards the buffers and sends Frame and Released at 60 Hz. It holds the
current GPU buffer until replaced. It sends 28 keys 250 ms apart (along the records, into the player and back)
from second 1 to second 8, then lets the screen settle.

* `frame_us` times drawing through the Commit reply. Separate the first
  frame and use `at_ms` to select the navigation interval.
* `event_us` times handling a remote event, including updating the models.
* `key_us` runs from sending a key to observing the next commit at a
  simulated refresh. This is a proxy for responsiveness. It cannot tell
  whether a pixel changed or when a TV displayed it.
* The two CPU readings are process CPU seconds during navigation and
  during about two seconds of idle time. They include the stand-in.
  VmHWM is peak process RSS in KiB.

Set `ENCORE_SNAPSHOT=screen.png` to capture the settled screen after the
idle reading, outside the timed interval.

This excludes the shell's copy or import, composition, scanout, network,
audio and the rest of the app cgroup. Check those separately on the box.

For fault injection with a real render node set `ENCORE_REJECT=AttachDmabuf`
or `ENCORE_REJECT=Commit` (the sixth GPU commit). Check for continued
software frames after the warning. Set `ENCORE_FINISH=1` for a synchronous
GPU diagnostic that includes a GL finish before handing each buffer off.
