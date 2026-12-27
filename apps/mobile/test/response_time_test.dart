import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_error.dart';
import 'package:harkroom/state/response_time.dart';

/// 답을 차례로 낸다. 숫자면 그 ms, 아니면 던진다. 다 쓰면 마지막 것을 되풀이한다.
class _Probe {
  _Probe(this.answers);
  final List<Object> answers;
  int calls = 0;

  Future<int> call() async {
    final a = answers[calls < answers.length ? calls : answers.length - 1];
    calls++;
    return a is int ? a : throw a;
  }
}

final _lost = NetworkError('끊김');

void main() {
  late List<ResponseTime> seen;
  setUp(() => seen = []);

  ResponseTimeWatch watch(_Probe p, {bool connected = true}) {
    final w = ResponseTimeWatch(probe: p.call, connected: connected, onChange: seen.add);
    addTearDown(w.stop);
    return w;
  }

  testWidgets('첫 값을 버리고 세 값의 중앙값을 낸다 — 그 뒤는 30초마다 한 번', (tester) async {
    final p = _Probe([600, 50, 40, 90, 60]);
    final w = watch(p);
    expect(seen.single.state, ResponseTimeState.measuring);
    await tester.pump();
    expect(p.calls, 4);
    expect((seen.last.state, seen.last.ms), (ResponseTimeState.measured, 50));

    await tester.pump(responseTimeEvery);
    expect(p.calls, 5);
    expect(seen.last.ms, 60); // 40·90·60
    w.stop();
    await tester.pump(responseTimeEvery * 3);
    expect(p.calls, 5);
  });

  testWidgets('붙어 있으면 한 번 실패로 알리지 않고 3초 뒤 다시 잰다', (tester) async {
    final w = watch(_Probe([_lost, 9, 20, 20, 20]));
    await tester.pump();
    expect(seen, hasLength(1));
    await tester.pump(responseTimeRetry);
    expect(seen.map((s) => s.state), [ResponseTimeState.measuring, ResponseTimeState.measured]);
    w.stop();
  });

  testWidgets('붙어 있는데 두 번 실패하면 「재지 못했다」', (tester) async {
    final w = watch(_Probe([_lost]));
    await tester.pump();
    await tester.pump(responseTimeRetry);
    expect(seen.last.state, ResponseTimeState.failed);
    w.stop();
  });

  testWidgets('이어져 있지 않으면 바로 알린다 — 서버가 실패로 답했으면 닿은 것이다', (tester) async {
    final a = watch(_Probe([_lost]), connected: false);
    await tester.pump();
    expect(seen.last.state, ResponseTimeState.unreachable);
    a.stop();
    final b = watch(_Probe([ApiError(503, 'x', 'x')]), connected: false);
    await tester.pump();
    expect(seen.last.state, ResponseTimeState.failed);
    b.stop();
  });

  testWidgets('0ms 는 1ms 로 적는다', (tester) async {
    final w = watch(_Probe([0]));
    await tester.pump();
    expect(seen.last.ms, 1);
    w.stop();
  });
}
