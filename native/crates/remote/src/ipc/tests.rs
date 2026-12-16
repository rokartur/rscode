//! Cases of base/parts/ipc/test/common/ipc.test.ts, plus the exact bytes upstream's ipc.ts writes: every hex string
//! below was produced by running ipc.ts `serialize`/`ChannelClient`/`ChannelServer` at 1.148.0 under Bun.

use super::*;
use crate::testing::{Outbox, TestClock};
use serde_json::json;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
}

fn bytes_of(value: &Value) -> String {
    let mut out = Vec::new();
    serialize(&mut out, value);
    hex(&out)
}

fn decode(text: &str) -> serde_json::Result<Value> {
    deserialize(&mut BufferReader::new(&unhex(text)))
}

fn hexes(messages: Vec<Vec<u8>>) -> Vec<String> {
    messages.iter().map(|message| hex(message)).collect()
}

// ---- codec ---------------------------------------------------------------------------------------------------------

#[test]
fn values_serialize_to_upstreams_bytes_and_back() {
    let cases = [
        (Value::Undefined, "00"),
        (Value::from(""), "0100"),
        (Value::from("polo"), "0104706f6c6f"),
        (Value::from("héllo ✓"), "010a68c3a96c6c6f20e29c93"),
        (Value::from("x".repeat(200).as_str()), &format!("01c801{}", "78".repeat(200))),
        (Value::Int(0), "0600"),
        (Value::Int(127), "067f"),
        (Value::Int(128), "068001"),
        (Value::Int(i32::MAX), "06ffffffff07"),
        (Value::Int(-1), "06ffffffff0f"),
        (Value::Int(i32::MIN), "068080808008"),
        (Value::VSBuffer(b"ab".to_vec()), "03026162"),
        (Value::Buffer(vec![1, 2, 3]), "0203010203"),
        (Value::Array(vec![]), "0400"),
        (Value::Object(json!(null)), "05046e756c6c"),
        (Value::Object(json!({"b": 1, "a": [1, "x"], "c": {"d": null}})), "05227b2262223a312c2261223a5b312c2278225d2c2263223a7b2264223a6e756c6c7d7d"),
        (Value::Object(json!({"s": "a\"b\\c\n\u{1}/\u{2028}"})), "051b7b2273223a22615c22625c5c635c6e5c75303030312fe280a8227d"),
    ];
    for (value, expected) in cases {
        assert_eq!(bytes_of(&value), expected, "{value:?}");
        assert_eq!(decode(expected).unwrap(), value, "{expected}");
    }
}

#[test]
fn json_values_take_the_type_upstreams_serialize_picks() {
    let cases = [
        (json!(true), "050474727565"),
        (json!(false), "050566616c7365"),
        (json!(42.6), "050434322e36"),
        (json!(-0.5), "05042d302e35"),
        (json!(-0.0), "0600"),
        (json!(1.0), "0601"),
        (json!(2147483648u64), "050a32313437343833363438"),
        (json!(123412341234u64), "050c313233343132333431323334"),
        (json!(-2147483648i64), "068080808008"),
        (json!(-2147483649i64), "050b2d32313437343833363439"),
        (json!({}), "05027b7d"),
        (json!("polo"), "0104706f6c6f"),
        (json!([1, ["a", [2]], {"k": "v"}]), "0403060104020101610401060205097b226b223a2276227d"),
    ];
    for (json, expected) in cases {
        assert_eq!(bytes_of(&Value::from_json(json.clone())), expected, "{json}");
    }
}

/// ipc.test.ts "round trips numbers".
#[test]
fn round_trips_numbers() {
    let input = Value::from_json(json!([0, 1, -1, 12345, -12345, 42.6, 123412341234u64]));
    let bytes = bytes_of(&input);
    assert_eq!(bytes, "04070600060106ffffffff0f06b96006c79fffff0f050434322e36050c313233343132333431323334");
    assert_eq!(decode(&bytes).unwrap(), input);
}

#[test]
fn numbers_in_objects_are_written_as_json_stringify_writes_them() {
    let cases = [
        (1e21, "1e+21"),
        (1.5e-7, "1.5e-7"),
        (0.000001, "0.000001"),
        (1e-7, "1e-7"),
        (123.456, "123.456"),
        (-0.5, "-0.5"),
        (100.0, "100"),
        (5e-324, "5e-324"),
        (1.7976931348623157e308, "1.7976931348623157e+308"),
        (0.1 + 0.2, "0.30000000000000004"),
        (123e20, "1.23e+22"),
        (1234567.125, "1234567.125"),
        (-1e-7, "-1e-7"),
        (9007199254740992.0, "9007199254740992"),
        (4.35, "4.35"),
        (-0.0, "0"),
    ];
    for (number, expected) in cases {
        assert_eq!(json_stringify(&json!({ "n": number })), format!("{{\"n\":{expected}}}"), "{number}");
    }
}

#[test]
fn reads_past_the_end_and_unknown_types_as_upstream() {
    assert_eq!(decode("").unwrap(), Value::Undefined);
    assert_eq!(decode("09").unwrap(), Value::Undefined);
    // A five-byte VQL is a 32-bit int; past 32 bits the shift wraps as JS `<<` does.
    assert_eq!(decode("06ffffffff0f").unwrap(), Value::Int(-1));
    assert_eq!(decode("0680808080807f").unwrap(), Value::Int(1016));
    // A length past the end reads what is left; invalid UTF-8 decodes to U+FFFD.
    assert_eq!(decode("0105ab").unwrap(), Value::from("\u{fffd}"));
    assert_eq!(decode("0105").unwrap(), Value::from(""));
    assert_eq!(decode("02056162").unwrap(), Value::Buffer(b"ab".to_vec()));
    // A missing VQL byte ends the number.
    assert_eq!(decode("0680").unwrap(), Value::Int(0));
    assert_eq!(decode("0402060106").unwrap(), Value::Array(vec![Value::Int(1), Value::Int(0)]));
    // A negative length reads nothing.
    assert_eq!(decode("01ffffffff0f61").unwrap(), Value::from(""));
    assert!(decode("05027b7b").is_err());
    assert!(decode("040105027b7b").is_err());
}

// ---- ChannelClient over upstream's wire ----------------------------------------------------------------------------

fn header_message(header: Value, body: Value) -> Vec<u8> {
    let mut out = Vec::new();
    serialize(&mut out, &header);
    serialize(&mut out, &body);
    out
}

fn response(kind: i32, id: i32, body: Value) -> Vec<u8> {
    header_message(Value::Array(vec![Value::Int(kind), Value::Int(id)]), body)
}

/// The result of a call that has settled by now: everything here runs synchronously, so a call that has not is a
/// failure, not something to wait for.
fn settled<T>(mut receiver: oneshot::Receiver<T>) -> Result<T, oneshot::Canceled> {
    receiver.try_recv().map(|result| result.expect("the call has settled"))
}

fn now<T>(receiver: &mut oneshot::Receiver<T>) -> Option<T> {
    receiver.try_recv().unwrap()
}

fn recorder() -> (Arc<Mutex<Vec<Value>>>, impl Fn(&Value) + Send + Sync + 'static) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    (seen, move |value: &Value| sink.lock().unwrap().push(value.clone()))
}

/// The client's side of a session against upstream's `ChannelClient` (see the module doc): every message it writes,
/// byte for byte, from requests queued before `Initialize` to `dispose`.
#[test]
fn the_client_writes_upstreams_bytes_through_a_whole_session() {
    let outbox = Arc::new(Outbox::default());
    let client = ChannelClient::new(outbox.clone());
    let channel = client.channel("testchannel");

    let mut marco = channel.call("marco", Value::Undefined, &CancellationToken::none());
    let source = CancellationTokenSource::new();
    let mut queued_then_cancelled = channel.call("neverCompleteCT", Value::Undefined, &source.token());
    source.cancel();
    let mut already_cancelled = channel.call("x", Value::Undefined, &CancellationToken::cancelled());
    let on_pong = channel.listen("onPong", Value::Undefined);
    let (pongs, listener) = recorder();
    let first = on_pong.subscribe(listener);
    assert!(outbox.take().is_empty(), "nothing goes out before Initialize");
    assert_eq!(now(&mut queued_then_cancelled), Some(Err(CallError::Canceled)));
    assert_eq!(now(&mut already_cancelled), Some(Err(CallError::Canceled)));

    client.on_message(&unhex("040106c80100")).unwrap();
    assert_eq!(hexes(outbox.take()), ["040406640600010b746573746368616e6e656c01056d6172636f00", "040406660603010b746573746368616e6e656c01066f6e506f6e6700"]);

    client.on_message(&response(201, 0, "polo".into())).unwrap();
    assert_eq!(now(&mut marco), Some(Ok("polo".into())));
    client.on_message(&response(204, 3, "hello".into())).unwrap();
    assert_eq!(*pongs.lock().unwrap(), [Value::from("hello")]);

    drop(first);
    assert_eq!(hexes(outbox.take()), ["04020667060300"]);
    client.on_message(&response(204, 3, "unheard".into())).unwrap();
    let second = on_pong.subscribe(|_| {});
    assert_eq!(hexes(outbox.take()), ["040406660603010b746573746368616e6e656c01066f6e506f6e6700"], "a resubscription reuses the id");

    let source = CancellationTokenSource::new();
    let mut buffers = channel.call("neverCompleteCT", Value::Array(vec![Value::VSBuffer(vec![0; 2]), Value::VSBuffer(vec![0; 3])]), &source.token());
    assert_eq!(hexes(outbox.take()), ["040406640604010b746573746368616e6e656c010f6e65766572436f6d706c65746543540402030200000303000000"]);
    source.cancel();
    assert_eq!(hexes(outbox.take()), ["04020665060400"]);
    assert_eq!(now(&mut buffers), Some(Err(CallError::Canceled)));
    source.cancel();
    assert!(outbox.take().is_empty());

    let mut error = channel.call("error", "nice error".into(), &CancellationToken::none());
    client.on_message(&response(202, 5, Value::Object(json!({"message": "nice error", "name": "Error", "stack": ["Error: nice error", "  at x"]})))).unwrap();
    let expected = ErrorData { message: "nice error".into(), name: Some("Error".into()), stack: Some("Error: nice error\n  at x".into()) };
    assert_eq!(now(&mut error), Some(Err(CallError::Error(expected))));
    let mut object = channel.call("obj", Value::Undefined, &CancellationToken::none());
    client.on_message(&response(203, 6, Value::Object(json!({"code": "E"})))).unwrap();
    assert_eq!(now(&mut object), Some(Err(CallError::Value(Value::Object(json!({"code": "E"}))))));

    let mut pending = channel.call("pending", Value::Undefined, &CancellationToken::none());
    outbox.take();
    client.dispose();
    assert_eq!(hexes(outbox.take()), ["04020667060300", "04020665060700"], "dispose ends what is active, oldest first");
    assert_eq!(now(&mut pending), Some(Err(CallError::Canceled)));
    drop(second);
    client.dispose();
    assert!(outbox.take().is_empty());
}

#[test]
fn a_disposed_client_rejects_calls_and_never_listens() {
    let outbox = Arc::new(Outbox::default());
    let client = ChannelClient::new(outbox.clone());
    client.on_message(&unhex("040106c80100")).unwrap();
    client.dispose();
    let mut call = client.channel("c").call("x", Value::Undefined, &CancellationToken::none());
    assert_eq!(now(&mut call), Some(Err(CallError::Canceled)));
    let (seen, listener) = recorder();
    let _subscription = client.channel("c").listen("e", Value::Undefined).subscribe(listener);
    client.on_message(&response(204, 0, "x".into())).unwrap();
    assert!(outbox.take().is_empty());
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn a_listen_left_before_initialize_is_never_sent() {
    let outbox = Arc::new(Outbox::default());
    let client = ChannelClient::new(outbox.clone());
    let event = client.channel("c").listen("e", Value::Undefined);
    drop(event.subscribe(|_| {}));
    let mut call = client.channel("c").call("x", Value::Undefined, &CancellationToken::none());
    client.on_message(&unhex("040106c80100")).unwrap();
    assert_eq!(hexes(outbox.take()), ["04040664060101016301017800"]);
    assert_eq!(now(&mut call), None);
}

#[test]
fn the_second_listener_and_the_first_leaving_send_nothing() {
    let outbox = Arc::new(Outbox::default());
    let client = ChannelClient::new(outbox.clone());
    client.on_message(&unhex("040106c80100")).unwrap();
    let event = client.channel("c").listen("e", Value::Undefined);
    let (first_seen, first_listener) = recorder();
    let (second_seen, second_listener) = recorder();
    let first = event.subscribe(first_listener);
    let second = event.subscribe(second_listener);
    assert_eq!(outbox.take().len(), 1);
    client.on_message(&response(204, 0, Value::Int(1))).unwrap();
    drop(first);
    assert!(outbox.take().is_empty());
    client.on_message(&response(204, 0, Value::Int(2))).unwrap();
    assert_eq!(*first_seen.lock().unwrap(), [Value::Int(1)]);
    assert_eq!(*second_seen.lock().unwrap(), [Value::Int(1), Value::Int(2)]);
    drop(second);
    assert_eq!(hexes(outbox.take()), ["04020667060000"]);
}

#[test]
fn a_listener_removed_during_a_fire_is_not_called() {
    let client = ChannelClient::new(Arc::new(Outbox::default()));
    client.on_message(&unhex("040106c80100")).unwrap();
    let event = client.channel("c").listen("e", Value::Undefined);
    let later: Arc<Mutex<Option<EventSubscription>>> = Arc::default();
    let dropper = later.clone();
    let _first = event.subscribe(move |_| drop(dropper.lock().unwrap().take()));
    let (seen, listener) = recorder();
    *later.lock().unwrap() = Some(event.subscribe(listener));
    let (added_seen, added_listener) = recorder();
    let added: Arc<Mutex<Option<EventSubscription>>> = Arc::default();
    client.on_message(&response(204, 0, Value::Int(1))).unwrap();
    *added.lock().unwrap() = Some(event.subscribe(added_listener));
    client.on_message(&response(204, 0, Value::Int(2))).unwrap();
    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(*added_seen.lock().unwrap(), [Value::Int(2)]);
}

#[test]
fn responses_reach_only_their_own_handler() {
    let outbox = Arc::new(Outbox::default());
    let client = ChannelClient::new(outbox.clone());
    client.on_message(&unhex("040106c80100")).unwrap();
    let mut call = client.channel("c").call("x", Value::Undefined, &CancellationToken::none());
    let (seen, listener) = recorder();
    let _subscription = client.channel("c").listen("e", Value::Undefined).subscribe(listener);
    // An event fire to a call's id does not settle it; a reply to an event's id fires it (upstream's handler fires on
    // any response); an unknown id or type, or a header that is not an array, is ignored.
    client.on_message(&response(204, 0, "fire".into())).unwrap();
    assert_eq!(now(&mut call), None);
    client.on_message(&response(201, 1, "reply".into())).unwrap();
    client.on_message(&response(201, 7, "nobody".into())).unwrap();
    client.on_message(&response(205, 0, "unknown".into())).unwrap();
    client.on_message(&response(100, 0, "request".into())).unwrap();
    client.on_message(&header_message(Value::Int(201), "no header".into())).unwrap();
    client.on_message(&header_message(Value::Array(vec![Value::Int(201), "0".into()]), "string id".into())).unwrap();
    client.on_message(&header_message(Value::Array(vec![Value::from("201"), Value::Int(0)]), "string type".into())).unwrap();
    assert_eq!(now(&mut call), None);
    assert_eq!(*seen.lock().unwrap(), [Value::from("reply")]);
    client.on_message(&response(201, 0, "late".into())).unwrap();
    assert_eq!(now(&mut call), Some(Ok("late".into())));
    // Settled: a second reply and a cancel change nothing.
    client.on_message(&response(201, 0, "again".into())).unwrap();
    assert!(client.on_message(&unhex("05027b7b")).is_err());
    assert!(outbox.take().len() == 2);
}

/// Settling, cancelling or leaving one request leaves every other request's cancellation and `dispose` entry alone.
#[test]
fn settling_or_leaving_one_request_keeps_the_others_cancellable() {
    let outbox = Arc::new(Outbox::default());
    let client = ChannelClient::new(outbox.clone());
    client.on_message(&unhex("040106c80100")).unwrap();
    let channel = client.channel("c");
    let source = CancellationTokenSource::new();
    let mut first = channel.call("x", Value::Undefined, &source.token());
    let mut second = channel.call("x", Value::Undefined, &CancellationToken::none());
    let mut third = channel.call("x", Value::Undefined, &CancellationToken::none());
    drop(channel.listen("e", Value::Undefined).subscribe(|_| {}));
    client.on_message(&response(201, 2, Value::Int(2))).unwrap();
    outbox.take();
    source.cancel();
    assert_eq!(hexes(outbox.take()), ["04020665060000"]);
    assert_eq!(now(&mut first), Some(Err(CallError::Canceled)));
    client.dispose();
    assert_eq!(hexes(outbox.take()), ["04020665060100"]);
    assert_eq!(now(&mut second), Some(Err(CallError::Canceled)));
    assert_eq!(now(&mut third), Some(Ok(Value::Int(2))));
}

#[test]
fn a_cancel_after_the_reply_sends_nothing() {
    let outbox = Arc::new(Outbox::default());
    let client = ChannelClient::new(outbox.clone());
    client.on_message(&unhex("040106c80100")).unwrap();
    let source = CancellationTokenSource::new();
    let mut call = client.channel("c").call("x", Value::Undefined, &source.token());
    client.on_message(&response(201, 0, Value::Int(1))).unwrap();
    outbox.take();
    source.cancel();
    assert!(outbox.take().is_empty());
    assert_eq!(now(&mut call), Some(Ok(Value::Int(1))));
}

#[test]
fn a_promise_error_is_rebuilt_as_upstreams_error() {
    let cases = [
        (json!({"message": "m", "name": "N", "stack": "one\ntwo"}), ErrorData { message: "m".into(), name: Some("N".into()), stack: Some("one\ntwo".into()) }),
        (json!({"message": "m"}), ErrorData { message: "m".into(), name: None, stack: None }),
        (json!({"name": "N", "stack": [1, "b"]}), ErrorData { message: String::new(), name: Some("N".into()), stack: Some("\nb".into()) }),
    ];
    for (body, expected) in cases {
        assert_eq!(ErrorData::from_value(&Value::Object(body)), expected);
    }
    assert_eq!(ErrorData::from_value(&Value::Undefined), ErrorData::default());
}

// ---- ChannelServer -------------------------------------------------------------------------------------------------

#[derive(Default)]
struct TestService {
    pongs: Mutex<Vec<(u64, Arc<EventSink>)>>,
    next: Mutex<u64>,
    never: Mutex<Vec<Reply>>,
}

impl TestService {
    fn ping(&self, message: &str) {
        let sinks: Vec<Arc<EventSink>> = self.pongs.lock().unwrap().iter().map(|(_, sink)| sink.clone()).collect();
        for sink in sinks {
            sink.fire(&message.into());
        }
    }

    fn has_pong_listeners(&self) -> bool {
        !self.pongs.lock().unwrap().is_empty()
    }
}

struct PongSubscription(Arc<TestService>, u64);

impl Drop for PongSubscription {
    fn drop(&mut self) {
        self.0.pongs.lock().unwrap().retain(|(key, _)| *key != self.1);
    }
}

/// ipc.test.ts `TestChannel` over `TestService`.
struct TestChannel(Arc<TestService>);

fn canceled() -> ErrorData {
    ErrorData { message: "Canceled".into(), name: Some("Canceled".into()), stack: None }
}

impl ServerChannel for TestChannel {
    fn call(&self, _ctx: &Value, command: &str, arg: Value, token: CancellationToken, reply: Reply) {
        match command {
            "marco" => reply.resolve("polo".into()),
            "error" => {
                let Value::String(message) = arg else { panic!("error takes a message") };
                reply.reject(ErrorData { message, name: Some("Error".into()), stack: Some("Error: nice error\n    at x".into()) });
            }
            "neverComplete" => self.0.never.lock().unwrap().push(reply),
            "neverCompleteCT" => {
                let reply = Mutex::new(Some(reply));
                let listener = token.on_cancellation_requested(move || {
                    if let Some(reply) = reply.lock().unwrap().take() {
                        reply.reject(canceled());
                    }
                });
                std::mem::forget(listener);
            }
            "buffersLength" => {
                let Value::Array(buffers) = arg else { panic!("buffersLength takes buffers") };
                let length = buffers.iter().map(|buffer| if let Value::VSBuffer(bytes) = buffer { bytes.len() as i32 } else { 0 }).sum();
                reply.resolve(Value::Int(length));
            }
            "context" => reply.resolve(_ctx.clone()),
            "obj" => reply.reject_value(Value::Object(json!({"code": "E"}))),
            _ => reply.reject(ErrorData { message: "not implemented".into(), name: Some("Error".into()), stack: None }),
        }
    }

    fn listen(&self, _ctx: &Value, event: &str, _arg: Value, sink: EventSink) -> Box<dyn Send> {
        assert_eq!(event, "onPong");
        let key = {
            let mut next = self.0.next.lock().unwrap();
            *next += 1;
            *next
        };
        self.0.pongs.lock().unwrap().push((key, Arc::new(sink)));
        Box::new(PongSubscription(self.0.clone(), key))
    }
}

fn request(kind: i32, id: i32, channel: &str, name: &str, body: Value) -> Vec<u8> {
    header_message(Value::Array(vec![Value::Int(kind), Value::Int(id), channel.into(), name.into()]), body)
}

fn served() -> (Arc<Outbox>, ChannelServer, Arc<TestService>, Arc<TestClock>) {
    let outbox = Arc::new(Outbox::default());
    let clock = Arc::new(TestClock::default());
    let server = ChannelServer::new(outbox.clone(), "ctx".into(), clock.clone(), UNKNOWN_CHANNEL_TIMEOUT);
    let service = Arc::new(TestService::default());
    server.register_channel("testchannel", Arc::new(TestChannel(service.clone())));
    (outbox, server, service, clock)
}

#[test]
fn the_server_writes_upstreams_replies_and_events() {
    let (outbox, server, service, _clock) = served();
    assert_eq!(hexes(outbox.take()), ["040106c80100"]);
    server.on_message(&request(100, 1, "testchannel", "error", "nice error".into())).unwrap();
    server.on_message(&request(100, 2, "testchannel", "obj", Value::Undefined)).unwrap();
    server.on_message(&request(100, 3, "testchannel", "buffersLength", Value::Array(vec![Value::VSBuffer(vec![0; 2]), Value::VSBuffer(vec![0; 3])]))).unwrap();
    server.on_message(&request(102, 4, "testchannel", "onPong", Value::Undefined)).unwrap();
    service.ping("hello");
    server.on_message(&header_message(Value::Array(vec![Value::Int(103), Value::Int(4)]), Value::Undefined)).unwrap();
    service.ping("late");
    assert_eq!(
        hexes(outbox.take()),
        [
            "040206ca01060105507b226d657373616765223a226e696365206572726f72222c226e616d65223a224572726f72222c22737461636b223a5b224572726f723a206e696365206572726f72222c222020202061742078225d7d",
            "040206cb010602050c7b22636f6465223a2245227d",
            "040206c90106030605",
            "040206cc010604010568656c6c6f",
        ]
    );
    assert!(!service.has_pong_listeners(), "EventDispose ends the subscription");
}

#[test]
fn a_cancel_reaches_the_calls_token_and_its_reply_still_goes_out() {
    let (outbox, server, _service, _clock) = served();
    outbox.take();
    server.on_message(&request(100, 0, "testchannel", "neverCompleteCT", Value::Undefined)).unwrap();
    assert!(outbox.take().is_empty());
    server.on_message(&header_message(Value::Array(vec![Value::Int(101), Value::Int(0)]), Value::Undefined)).unwrap();
    assert_eq!(hexes(outbox.take()), [hex(&response(202, 0, canceled().to_value()))]);
}

#[test]
fn an_unknown_channel_times_out_after_a_second() {
    let (outbox, server, service, clock) = served();
    outbox.take();
    server.on_message(&request(100, 9, "nochannel", "cmd", Value::Undefined)).unwrap();
    clock.advance(Duration::from_millis(400));
    server.on_message(&request(102, 10, "nochannel", "onPong", Value::Undefined)).unwrap();
    assert_eq!(server.tick(), Some(Duration::from_millis(1000)));
    clock.advance(Duration::from_millis(599));
    assert_eq!(server.tick(), Some(Duration::from_millis(1000)));
    assert!(outbox.take().is_empty());
    clock.advance(Duration::from_millis(1));
    assert_eq!(server.tick(), Some(Duration::from_millis(1400)));
    assert_eq!(hexes(outbox.take()), ["040206ca01060905567b226e616d65223a22556e6b6e6f776e206368616e6e656c222c226d657373616765223a224368616e6e656c206e616d6520276e6f6368616e6e656c272074696d6564206f757420616674657220313030306d73227d"]);
    clock.advance(Duration::from_millis(400));
    assert_eq!(server.tick(), None);
    assert!(outbox.take().is_empty(), "a listen to an unknown channel gets no reply");
    // Upstream keeps a timed-out request pending: a later registerChannel still runs it.
    server.register_channel("nochannel", Arc::new(TestChannel(service.clone())));
    service.ping("now");
    assert_eq!(hexes(outbox.take()), [hex(&response(202, 9, ErrorData { message: "not implemented".into(), name: Some("Error".into()), stack: None }.to_value())), hex(&response(204, 10, "now".into()))]);
}

#[test]
fn a_request_for_a_channel_registered_in_time_runs_without_an_error() {
    let (outbox, server, service, clock) = served();
    outbox.take();
    server.on_message(&request(100, 1, "later", "marco", Value::Undefined)).unwrap();
    server.on_message(&request(100, 2, "other", "marco", Value::Undefined)).unwrap();
    server.register_channel("later", Arc::new(TestChannel(service)));
    assert_eq!(hexes(outbox.take()), [hex(&response(201, 1, "polo".into()))]);
    clock.advance(UNKNOWN_CHANNEL_TIMEOUT);
    assert_eq!(server.tick(), None);
    assert_eq!(outbox.take().len(), 1, "only `other` times out");
}

#[test]
fn a_disposed_server_ends_its_requests_and_reads_no_more() {
    let (outbox, server, service, _clock) = served();
    server.on_message(&request(100, 0, "testchannel", "neverCompleteCT", Value::Undefined)).unwrap();
    server.on_message(&request(102, 1, "testchannel", "onPong", Value::Undefined)).unwrap();
    outbox.take();
    server.dispose();
    assert!(!service.has_pong_listeners());
    assert_eq!(hexes(outbox.take()), [hex(&response(202, 0, canceled().to_value()))], "the cancelled call still replies");
    server.on_message(&request(100, 2, "testchannel", "marco", Value::Undefined)).unwrap();
    assert!(outbox.take().is_empty());
}

/// `TestChannel`'s `onPong` subscription, with the channel's `listen` held at `barrier` (twice) after it subscribed.
struct HeldListen(Arc<TestService>, Arc<std::sync::Barrier>);

impl ServerChannel for HeldListen {
    fn call(&self, _ctx: &Value, _command: &str, _arg: Value, _token: CancellationToken, _reply: Reply) {}

    fn listen(&self, ctx: &Value, event: &str, arg: Value, sink: EventSink) -> Box<dyn Send> {
        let subscription = TestChannel(self.0.clone()).listen(ctx, event, arg, sink);
        self.1.wait();
        self.1.wait();
        subscription
    }
}

/// A server disposed while a channel's `listen` runs ends that subscription once `listen` returns: no event goes out
/// after the dispose.
#[test]
fn a_subscription_made_while_the_server_is_disposed_ends() {
    let (outbox, server, service, _clock) = served();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    server.register_channel("held", Arc::new(HeldListen(service.clone(), barrier.clone())));
    outbox.take();
    std::thread::scope(|scope| {
        let listening = scope.spawn(|| server.on_message(&request(102, 1, "held", "onPong", Value::Undefined)).unwrap());
        barrier.wait();
        server.dispose();
        barrier.wait();
        listening.join().unwrap();
    });
    assert!(!service.has_pong_listeners(), "the subscription ended");
    service.ping("late");
    assert!(outbox.take().is_empty());
}

#[test]
fn a_reply_after_its_cancel_is_still_sent_and_an_unanswered_call_sends_nothing() {
    let (outbox, server, service, _clock) = served();
    server.on_message(&request(100, 0, "testchannel", "neverComplete", Value::Undefined)).unwrap();
    server.on_message(&header_message(Value::Array(vec![Value::Int(101), Value::Int(0)]), Value::Undefined)).unwrap();
    server.on_message(&header_message(Value::Array(vec![Value::Int(101), Value::Int(5)]), Value::Undefined)).unwrap();
    server.on_message(&request(105, 6, "testchannel", "marco", Value::Undefined)).unwrap();
    server.on_message(&header_message(Value::Array(vec![Value::Int(100)]), Value::Undefined)).unwrap();
    outbox.take();
    let reply = service.never.lock().unwrap().pop().unwrap();
    reply.resolve(Value::Int(3));
    assert_eq!(hexes(outbox.take()), [hex(&response(201, 0, Value::Int(3)))]);
}

// ---- IPCClient and IPCServer (ipc.test.ts "one to one") -------------------------------------------------------------

struct OneToOne {
    client: IpcClient,
    connection: IpcServerConnection,
    client_out: Arc<Outbox>,
    server_out: Arc<Outbox>,
    service: Arc<TestService>,
    clock: Arc<TestClock>,
    sent: Mutex<Vec<String>>,
}

impl OneToOne {
    /// ipc.test.ts `TestIPCServer.createConnection('client1')` with `testchannel` registered.
    fn new() -> Self {
        let clock = Arc::new(TestClock::default());
        let (client_out, server_out) = (Arc::new(Outbox::default()), Arc::new(Outbox::default()));
        let service = Arc::new(TestService::default());
        let channels: Vec<(String, Arc<dyn ServerChannel>)> = vec![("testchannel".into(), Arc::new(TestChannel(service.clone())))];
        let connection = IpcServerConnection::new(server_out.clone(), channels, clock.clone(), UNKNOWN_CHANNEL_TIMEOUT);
        let client = IpcClient::new(client_out.clone(), "client1".into(), clock.clone());
        let link = Self { client, connection, client_out, server_out, service, clock, sent: Mutex::default() };
        link.pump();
        link
    }

    /// Delivers messages both ways until neither side has anything to send; keeps what the client sent. No exchange here
    /// takes more than a few rounds, so sides that keep answering each other fail the test instead of filling memory.
    fn pump(&self) {
        for _ in 0..16 {
            let (up, down) = (self.client_out.take(), self.server_out.take());
            if up.is_empty() && down.is_empty() {
                return;
            }
            for message in up {
                self.sent.lock().unwrap().push(hex(&message));
                self.connection.on_message(&message).unwrap();
            }
            for message in down {
                self.client.on_message(&message).unwrap();
            }
        }
        panic!("the two sides are still answering each other");
    }

    fn call(&self, command: &str, arg: Value, token: &CancellationToken) -> oneshot::Receiver<CallResult> {
        let receiver = self.client.channel("testchannel").call(command, arg, token);
        self.pump();
        receiver
    }

    fn sent(&self) -> Vec<String> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }
}

#[test]
fn one_to_one_call_success() {
    let link = OneToOne::new();
    assert_eq!(link.sent(), ["0107636c69656e7431", "040106c80100"], "ctx first, then the client's own server's Initialize");
    assert_eq!(link.connection.ctx(), Some("client1".into()));
    assert_eq!(settled(link.call("marco", Value::Undefined, &CancellationToken::none())).unwrap(), Ok("polo".into()));
    assert_eq!(link.sent(), ["040406640600010b746573746368616e6e656c01056d6172636f00"]);
}

#[test]
fn one_to_one_call_error() {
    let link = OneToOne::new();
    let result = settled(link.call("error", "nice error".into(), &CancellationToken::none())).unwrap();
    let Err(CallError::Error(error)) = result else { panic!("{result:?}") };
    assert_eq!(error.message, "nice error");
}

#[test]
fn one_to_one_cancel_call_with_cancelled_cancellation_token() {
    let link = OneToOne::new();
    link.sent();
    let result = settled(link.call("neverCompleteCT", Value::Undefined, &CancellationToken::cancelled())).unwrap();
    assert_eq!(result, Err(CallError::Canceled));
    assert!(link.sent().is_empty());
}

#[test]
fn one_to_one_cancel_call_with_cancellation_token_sync() {
    let link = OneToOne::new();
    link.sent();
    let source = CancellationTokenSource::new();
    let receiver = link.call("neverCompleteCT", Value::Undefined, &source.token());
    source.cancel();
    link.pump();
    assert_eq!(settled(receiver).unwrap(), Err(CallError::Canceled));
    assert_eq!(link.sent(), ["040406640600010b746573746368616e6e656c010f6e65766572436f6d706c657465435400", "04020665060000"]);
}

#[test]
fn one_to_one_cancel_call_with_cancellation_token_async() {
    let link = OneToOne::new();
    let source = Arc::new(CancellationTokenSource::new());
    let receiver = link.call("neverCompleteCT", Value::Undefined, &source.token());
    std::thread::spawn(move || source.cancel()).join().unwrap();
    assert_eq!(settled(receiver).unwrap(), Err(CallError::Canceled));
}

#[test]
fn one_to_one_listen_to_events() {
    let link = OneToOne::new();
    let (messages, listener) = recorder();
    let _subscription = link.client.channel("testchannel").listen("onPong", Value::Undefined).subscribe(listener);
    link.pump();
    assert!(messages.lock().unwrap().is_empty());
    link.service.ping("hello");
    link.pump();
    assert_eq!(*messages.lock().unwrap(), [Value::from("hello")]);
    link.service.ping("world");
    link.pump();
    assert_eq!(*messages.lock().unwrap(), [Value::from("hello"), Value::from("world")]);
}

#[test]
fn one_to_one_listen_to_events_resubscribe() {
    let link = OneToOne::new();
    let on_pong = link.client.channel("testchannel").listen("onPong", Value::Undefined);
    let (messages, listener) = recorder();
    let first = on_pong.subscribe(listener);
    link.pump();
    link.service.ping("hello");
    link.pump();
    assert_eq!(*messages.lock().unwrap(), [Value::from("hello")]);
    drop(first);
    link.pump();
    assert!(!link.service.has_pong_listeners());
    let sink = messages.clone();
    let _second = on_pong.subscribe(move |message| sink.lock().unwrap().push(message.clone()));
    link.pump();
    assert_eq!(*messages.lock().unwrap(), [Value::from("hello")]);
    link.service.ping("world");
    link.pump();
    assert_eq!(*messages.lock().unwrap(), [Value::from("hello"), Value::from("world")]);
}

#[test]
fn one_to_one_buffers_in_arrays() {
    let link = OneToOne::new();
    let buffers = Value::Array(vec![Value::VSBuffer(vec![0; 2]), Value::VSBuffer(vec![0; 3])]);
    assert_eq!(settled(link.call("buffersLength", buffers, &CancellationToken::none())).unwrap(), Ok(Value::Int(5)));
}

/// ipc.test.ts "request rejects ... on the deferred path": a call made before `Initialize` waits for it. (The circular
/// argument that makes upstream's deferred serialization throw has no Rust counterpart: `serialize` cannot fail.)
#[test]
fn a_call_before_initialize_is_sent_when_it_arrives() {
    let client_out = Arc::new(Outbox::default());
    let server_out = Arc::new(Outbox::default());
    let client = ChannelClient::new(client_out.clone());
    let _server = ChannelServer::new(server_out.clone(), "ctx".into(), Arc::new(TestClock::default()), UNKNOWN_CHANNEL_TIMEOUT);
    let _call = client.channel("testchannel").call("cmd", Value::Undefined, &CancellationToken::none());
    assert!(client_out.take().is_empty());
    let initialize = server_out.take();
    assert_eq!(initialize.len(), 1);
    client.on_message(&initialize[0]).unwrap();
    assert_eq!(hexes(client_out.take()), ["040406640600010b746573746368616e6e656c0103636d6400"]);
}

/// The server half calls the client's channels (`IPCClient.registerChannel`, ipc.test.ts "server gets pings from all
/// clients" for one client), with the client's ctx.
#[test]
fn the_server_calls_a_channel_the_client_registered() {
    let link = OneToOne::new();
    let service = Arc::new(TestService::default());
    link.client.register_channel("channel", Arc::new(TestChannel(service.clone())));
    let to_client = link.connection.client().unwrap();
    let (pings, listener) = recorder();
    let _subscription = to_client.channel("channel").listen("onPong", Value::Undefined).subscribe(listener);
    let context = to_client.channel("channel").call("context", Value::Undefined, &CancellationToken::none());
    link.pump();
    service.ping("hello 1");
    link.pump();
    assert_eq!(*pings.lock().unwrap(), [Value::from("hello 1")]);
    assert_eq!(settled(context).unwrap(), Ok("client1".into()));
    link.connection.dispose();
    link.client.dispose();
    link.pump();
    service.ping("hello 2");
    link.pump();
    assert_eq!(*pings.lock().unwrap(), [Value::from("hello 1")]);
    assert_eq!(link.connection.client().map(|_| ()), None);
}

#[test]
fn a_call_to_a_channel_the_client_never_registers_times_out() {
    let link = OneToOne::new();
    let to_client = link.connection.client().unwrap();
    let mut call = to_client.channel("download").call("x", Value::Undefined, &CancellationToken::none());
    link.pump();
    assert_eq!(link.client.tick(), Some(UNKNOWN_CHANNEL_TIMEOUT));
    assert_eq!(link.connection.tick(), None);
    assert_eq!(now(&mut call), None);
}

/// The connection's own server half times out a call to a channel the server does not have.
#[test]
fn a_call_to_a_channel_the_server_never_registers_times_out() {
    let link = OneToOne::new();
    let call = link.client.channel("nochannel").call("x", Value::Undefined, &CancellationToken::none());
    link.pump();
    assert_eq!(link.connection.tick(), Some(UNKNOWN_CHANNEL_TIMEOUT));
    link.clock.advance(UNKNOWN_CHANNEL_TIMEOUT);
    assert_eq!(link.connection.tick(), None);
    link.pump();
    let expected = ErrorData { message: "Channel name 'nochannel' timed out after 1000ms".into(), name: Some("Unknown channel".into()), stack: None };
    assert_eq!(settled(call).unwrap(), Err(CallError::Error(expected)));
}

/// `IPCClient.dispose` ends both halves: its calls are cancelled and the subscriptions it serves end.
#[test]
fn a_disposed_ipc_client_cancels_its_calls_and_ends_what_it_serves() {
    let link = OneToOne::new();
    let service = Arc::new(TestService::default());
    link.client.register_channel("channel", Arc::new(TestChannel(service.clone())));
    let _subscription = link.connection.client().unwrap().channel("channel").listen("onPong", Value::Undefined).subscribe(|_| {});
    let call = link.call("neverComplete", Value::Undefined, &CancellationToken::none());
    assert!(service.has_pong_listeners());
    link.sent();
    link.client.dispose();
    link.pump();
    assert_eq!(settled(call).unwrap(), Err(CallError::Canceled));
    assert_eq!(link.sent(), ["04020665060000"]);
    assert!(!service.has_pong_listeners());
}

#[test]
fn a_connection_before_its_first_message_has_no_ctx() {
    let connection = IpcServerConnection::new(Arc::new(Outbox::default()), vec![], Arc::new(TestClock::default()), UNKNOWN_CHANNEL_TIMEOUT);
    assert_eq!(connection.ctx(), None);
    assert_eq!(connection.tick(), None);
    assert!(connection.on_message(&unhex("05027b7b")).is_err());
    assert_eq!(connection.ctx(), None);
}
