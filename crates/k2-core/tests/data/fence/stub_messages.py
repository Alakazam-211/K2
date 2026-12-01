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
            return self._responses(req)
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
        if self._wants_bash(req):
            return self._bash_call(msg)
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

    @staticmethod
    def _wants_bash(req):
        """A turn that asks to "run the tool", offers a Bash tool and has no
        tool result yet: the reply is a Bash call (echo tool-ran-ok)."""
        if not any(t.get("name") == "Bash" for t in req.get("tools") or []):
            return False
        msgs = req.get("messages") or []
        if not msgs or msgs[-1].get("role") != "user":
            return False
        content = msgs[-1].get("content")
        blocks = content if isinstance(content, list) else [{"type": "text", "text": content or ""}]
        if any(b.get("type") == "tool_result" for b in blocks if isinstance(b, dict)):
            return False
        return any("run the tool" in (b.get("text") or "") for b in blocks if isinstance(b, dict))

    def _bash_call(self, msg):
        args = json.dumps({"command": "echo tool-ran-ok", "description": "Print a marker"})
        events = [
            ("message_start", {"type": "message_start", "message": msg}),
            ("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": "toolu_stub", "name": "Bash", "input": {}}}),
            ("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": args}}),
            ("content_block_stop", {"type": "content_block_stop", "index": 0}),
            ("message_delta", {"type": "message_delta", "delta": {"stop_reason": "tool_use", "stop_sequence": None}, "usage": {"output_tokens": 4}}),
            ("message_stop", {"type": "message_stop"}),
        ]
        self._sse(events)

    @staticmethod
    def _shell_call(req):
        """A Responses turn that asks to "run the tool", offers a shell tool
        and has no tool output yet: (name, arguments) of a call that runs
        `echo tool-ran-ok`, else None."""
        items = req.get("input") or []
        if not isinstance(items, list) or not items:
            return None
        if any(isinstance(it, dict) and it.get("type") == "function_call_output" for it in items[-3:]):
            return None
        text = json.dumps(items[-1])
        if "run the tool" not in text:
            return None
        names = {t.get("name") for t in req.get("tools") or [] if isinstance(t, dict)}
        for name, args in [
            ("shell", {"command": ["bash", "-lc", "echo tool-ran-ok"]}),
            ("shell_command", {"command": "echo tool-ran-ok"}),
            ("exec_command", {"cmd": "echo tool-ran-ok"}),
        ]:
            if name in names:
                return name, json.dumps(args)
        sys.stderr.write(f"stub: no shell tool among {sorted(n for n in names if n)}\n")
        return None

    def _responses(self, req):
        """The Responses API (Codex, Grok): one assistant message, streamed,
        with the full event sequence and response objects; or a shell call
        ([`_shell_call`])."""
        model = req.get("model", "stub-model")
        call = self._shell_call(req)
        if call:
            item = {"type": "function_call", "id": "fc_stub", "call_id": "call_stub", "name": call[0], "arguments": call[1], "status": "completed"}
            events = [
                ("response.created", {"type": "response.created", "response": {"id": "resp_stub", "object": "response", "created_at": 1700000000, "status": "in_progress", "model": model, "output": []}}),
                ("response.output_item.done", {"type": "response.output_item.done", "output_index": 0, "item": item}),
                ("response.completed", {"type": "response.completed", "response": {"id": "resp_stub", "object": "response", "created_at": 1700000000, "status": "completed", "model": model, "output": [item],
                    "usage": {"input_tokens": 10, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": 4, "output_tokens_details": {"reasoning_tokens": 0}, "total_tokens": 14}}}),
            ]
            for n, (_, d) in enumerate(events):
                d["sequence_number"] = n
            return self._sse(events)
        part = {"type": "output_text", "text": REPLY, "annotations": []}
        item = {"type": "message", "role": "assistant", "id": "msg_stub", "status": "completed", "content": [part]}
        usage = {
            "input_tokens": 10,
            "input_tokens_details": {"cached_tokens": 0},
            "output_tokens": 4,
            "output_tokens_details": {"reasoning_tokens": 0},
            "total_tokens": 14,
        }

        def response(status, output, use):
            return {
                "id": "resp_stub", "object": "response", "created_at": 1700000000, "status": status, "model": model,
                "output": output, "usage": use, "error": None, "incomplete_details": None, "instructions": None,
                "parallel_tool_calls": True, "tool_choice": "auto", "tools": [], "temperature": 1.0, "top_p": 1.0,
                "metadata": {},
            }

        events = [
            ("response.created", {"type": "response.created", "response": response("in_progress", [], None)}),
            ("response.in_progress", {"type": "response.in_progress", "response": response("in_progress", [], None)}),
            ("response.output_item.added", {"type": "response.output_item.added", "output_index": 0, "item": dict(item, status="in_progress", content=[])}),
            ("response.content_part.added", {"type": "response.content_part.added", "item_id": "msg_stub", "output_index": 0, "content_index": 0, "part": dict(part, text="")}),
            ("response.output_text.delta", {"type": "response.output_text.delta", "item_id": "msg_stub", "output_index": 0, "content_index": 0, "delta": REPLY}),
            ("response.output_text.done", {"type": "response.output_text.done", "item_id": "msg_stub", "output_index": 0, "content_index": 0, "text": REPLY}),
            ("response.content_part.done", {"type": "response.content_part.done", "item_id": "msg_stub", "output_index": 0, "content_index": 0, "part": part}),
            ("response.output_item.done", {"type": "response.output_item.done", "output_index": 0, "item": item}),
            ("response.completed", {"type": "response.completed", "response": response("completed", [item], usage)}),
        ]
        for n, (_, d) in enumerate(events):
            d["sequence_number"] = n
        self._sse(events)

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
