"""Ask the game's local gRPC server (127.0.0.1:2942) what it serves, via server reflection.

Read-only: calls only the reflection and health services. On 4.10.201 LIVE both answer
UNIMPLEMENTED (see SOURCES.md). Needs grpcio and grpcio-reflection.
Usage: probe2942.py
"""
import grpc
from grpc_reflection.v1alpha import reflection_pb2

ch = grpc.insecure_channel("127.0.0.1:2942")
grpc.channel_ready_future(ch).result(timeout=5)
for svc in ["grpc.reflection.v1.ServerReflection", "grpc.reflection.v1alpha.ServerReflection"]:
    call = ch.stream_stream(
        f"/{svc}/ServerReflectionInfo",
        request_serializer=reflection_pb2.ServerReflectionRequest.SerializeToString,
        response_deserializer=reflection_pb2.ServerReflectionResponse.FromString,
    )
    try:
        r = next(call(iter([reflection_pb2.ServerReflectionRequest(list_services="")]), timeout=5))
        print(svc, "OK", [s.name for s in r.list_services_response.service])
    except grpc.RpcError as e:
        print(svc, e.code(), e.details())
health = ch.unary_unary("/grpc.health.v1.Health/Check",
                        request_serializer=lambda _: b"", response_deserializer=lambda b: b)
try:
    print("health", health(None, timeout=5))
except grpc.RpcError as e:
    print("health", e.code(), e.details())
