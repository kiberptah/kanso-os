"""Disposable guest greeter. Exercise the normal greetd PAM stack including oo7."""
import json
import os
import socket
import struct

with socket.socket(socket.AF_UNIX) as sock:
    sock.connect(os.environ["GREETD_SOCK"])

    def request(**message):
        raw = json.dumps(message).encode()
        sock.sendall(struct.pack("<I", len(raw)) + raw)
        length, = struct.unpack("<I", sock.recv(4, socket.MSG_WAITALL))
        return json.loads(sock.recv(length, socket.MSG_WAITALL))

    reply = request(type="create_session", username="tester")
    while reply["type"] == "auth_message":
        response = "kansovm" if reply["auth_message_type"] == "secret" else None
        reply = request(type="post_auth_message_response", response=response)
    if reply["type"] != "success":
        raise RuntimeError(reply)
    reply = request(type="start_session", cmd=["/usr/bin/kanso-session"], env=[])
    if reply["type"] != "success":
        raise RuntimeError(reply)
