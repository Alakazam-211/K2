"""A local stand-in for the Messages API (Claude Code), the Responses API
(Codex), chat completions and the Gemini API: every model call gets a
short text reply (streamed or not); count_tokens gets a count; anything
else gets 404. Logs each request path to stderr."""
import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

REPLY = "pong from the stub"


class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        sys.stderr.write("stub: " + (fmt % args) + "\n")

    def _json(self, code, obj):
        body = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self._json(404, {"type": "error", "error": {"type": "not_found_error", "message": "stub"}})

    def do_HEAD(self):
        self.send_response(200)
        self.send_header("content-length", "0")
        self.end_headers()

    def do_POST(self):
        n = int(self.headers.get("content-length") or 0)
        raw = self.rfile.read(n) if n else b"{}"
        try:
            req = json.loads(raw or b"{}")
        except ValueError:
            req = {}
        path = self.path.split("?")[0]
        sys.stderr.write(f"stub: body {path}: {raw[:300]!r}\n")
        if path.endswith("/responses"):
            return self._responses()
        if path.endswith("/chat/completions"):
            return self._chat(req)
        if ":streamGenerateContent" in path or ":generateContent" in path:
            return self._gemini(":streamGenerateContent" in path)
        if ":countTokens" in path:
            return self._json(200, {"totalTokens": 10})
        if path.endswith("/count_tokens"):
            return self._json(200, {"input_tokens": 10})
        if not path.endswith("/v1/messages"):
            return self._json(404, {"type": "error", "error": {"type": "not_found_error", "message": "stub"}})
        model = req.get("model", "claude-stub")
        msg = {
            "id": "msg_stub",
            "type": "message",
            "role": "assistant",
            "model": model,
            "content": [],
            "stop_reason": None,
            "stop_sequence": None,
            "usage": {"input_tokens": 10, "output_tokens": 1},
        }
        if not req.get("stream"):
            msg["content"] = [{"type": "text", "text": REPLY}]
            msg["stop_reason"] = "end_turn"
            return self._json(200, msg)
        events = [
            ("message_start", {"type": "message_start", "message": msg}),
            ("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            ("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": REPLY}}),
            ("content_block_stop", {"type": "content_block_stop", "index": 0}),
            ("message_delta", {"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": None}, "usage": {"output_tokens": 4}}),
            ("message_stop", {"type": "message_stop"}),
        ]
        self._sse(events)

    def _responses(self):
        """The Responses API (Codex): one assistant message, streamed."""
        item = {"type": "message", "role": "assistant", "id": "msg_stub", "content": [{"type": "output_text", "text": REPLY}]}
        usage = {"input_tokens": 10, "input_tokens_details": None, "output_tokens": 4, "output_tokens_details": None, "total_tokens": 14}
        self._sse([
            ("response.created", {"type": "response.created", "response": {"id": "resp_stub"}}),
            ("response.output_item.done", {"type": "response.output_item.done", "item": item}),
            ("response.completed", {"type": "response.completed", "response": {"id": "resp_stub", "usage": usage}}),
        ])

    def _chat(self, req):
        """OpenAI chat completions: one assistant message, streamed or not."""
        model = req.get("model", "stub-model")
        usage = {"prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14}
        if not req.get("stream"):
            return self._json(200, {
                "id": "chat_stub", "object": "chat.completion", "created": 0, "model": model,
                "choices": [{"index": 0, "message": {"role": "assistant", "content": REPLY}, "finish_reason": "stop"}],
                "usage": usage,
            })
        chunk = {"id": "chat_stub", "object": "chat.completion.chunk", "created": 0, "model": model}
        frames = [
            dict(chunk, choices=[{"index": 0, "delta": {"role": "assistant", "content": REPLY}, "finish_reason": None}]),
            dict(chunk, choices=[{"index": 0, "delta": {}, "finish_reason": "stop"}], usage=usage),
        ]
        body = ("".join(f"data: {json.dumps(f)}\n\n" for f in frames) + "data: [DONE]\n\n").encode()
        self._raw_sse(body)

    def _gemini(self, stream):
        """The Gemini API: one model message, streamed (alt=sse) or not."""
        reply = {
            "candidates": [{"content": {"parts": [{"text": REPLY}], "role": "model"}, "finishReason": "STOP", "index": 0}],
            "usageMetadata": {"promptTokenCount": 10, "candidatesTokenCount": 4, "totalTokenCount": 14},
            "modelVersion": "stub-model",
        }
        if not stream:
            return self._json(200, reply)
        self._raw_sse(f"data: {json.dumps(reply)}\n\n".encode())

    def _raw_sse(self, body):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def _sse(self, events):
        body = "".join(f"event: {e}\ndata: {json.dumps(d)}\n\n" for e, d in events).encode()
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


if __name__ == "__main__":
    ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
