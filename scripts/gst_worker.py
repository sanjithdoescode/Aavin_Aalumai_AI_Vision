"""Isolated Linux GStreamer worker. stdout carries only the fdsink media stream."""

import sys

import gi

gi.require_version("Gst", "1.0")
from gi.repository import Gst


def run():
    Gst.init(None)
    pipeline = Gst.parse_launch(sys.argv[1])
    pipeline.get_by_name("camera").set_property("location", sys.stdin.buffer.read().decode("utf-8"))
    try:
        if pipeline.set_state(Gst.State.PLAYING) == Gst.StateChangeReturn.FAILURE:
            return 1
        message = pipeline.get_bus().timed_pop_filtered(
            Gst.CLOCK_TIME_NONE, Gst.MessageType.ERROR | Gst.MessageType.EOS
        )
        if message.type == Gst.MessageType.ERROR:
            error, _ = message.parse_error()
            print(f"GStreamer error {error.domain}/{error.code}", file=sys.stderr)
            return 1
        return 0
    finally:
        pipeline.set_state(Gst.State.NULL)


if __name__ == "__main__":
    try:
        sys.exit(run())
    except Exception as exc:
        print(f"GStreamer setup failed ({type(exc).__name__})", file=sys.stderr)
        sys.exit(1)
