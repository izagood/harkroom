// 스레드에서 연결의 모델 고르기 — 옛 서버 물러남과 「저장된 척」 막기.
import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/models.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

void main() {
  test('pickable 이 없는 옛 서버의 연결은 읽지 않는다', () {
    expect(ThreadLineOption.fromJson({'id': 'p1', 'name': 'main', 'kind': 'pool', 'isDefault': true}), isNull);
    final line = ThreadLineOption.fromJson({
      'id': 'k1', 'name': 'team key', 'kind': 'key', 'tier': 2, 'pickable': false, 'needsModel': true, 'custom': true,
    })!;
    expect((line.tier, line.pickable, line.needsModel, line.custom), (2, false, true, true));
  });

  Future<(ApiClient, List<Object?>)> client(Map<String, Object?> row) async {
    final sent = <Object?>[];
    final c = ApiClient(
      baseUrl: 'https://example.com',
      httpClient: MockClient((req) async {
        sent.add(jsonDecode(req.body));
        return http.Response(jsonEncode({'row': row}), 200, headers: {'content-type': 'application/json'});
      }),
    );
    return (c, sent);
  }

  test('연결을 실어 보내고, 옛 서버가 연결을 버리면 저장된 것으로 읽지 않는다', () async {
    final (ok, sent) = await client({'agentId': 'a1', 'model': 'glm-4.6', 'credentialId': 'k1'});
    expect((await ok.setThreadAgentModel('c1', 'r1', 'a1', 'glm-4.6', null, credentialId: 'k1'))?.credentialId, 'k1');
    expect(sent.single, {'model': 'glm-4.6', 'effort': null, 'credentialId': 'k1'});

    final (old, _) = await client({'agentId': 'a1', 'model': 'glm-4.6'});
    await expectLater(old.setThreadAgentModel('c1', 'r1', 'a1', 'glm-4.6', null, credentialId: 'k1'), throwsA(isA<LineNotSaved>()));
  });

  test('연결을 고르지 않으면 지금처럼 credentialId 를 싣지 않는다', () async {
    final (c, sent) = await client({'agentId': 'a1', 'model': 'opus'});
    await c.setThreadAgentModel('c1', 'r1', 'a1', 'opus', null);
    expect(sent.single, {'model': 'opus', 'effort': null});
  });
}
