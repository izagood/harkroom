import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_media_file.dart';
import 'package:harkroom/api/api_client.dart';
import 'package:harkroom/api/api_error.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// 모바일 A2UI Video·AudioPlayer 는 첨부를 파일로 받아 연다 — iOS 재생기(AVPlayer)는 Range(206) 없는 http 주소를
/// 못 열고(-11850/-12939), 파일은 확장자로 형식을 고른다(확장자 없으면 -11828).
/// (testWidgets 와 한 파일에 두면 위젯 바인딩 때문에 실제 파일 IO 가 멈춘다 — 따로 둔다.)

const _id = '00000000-0000-4000-8000-0000000000b1';

void main() {
  group('a2uiMediaFile', () {
    late Directory dir;
    setUp(() => dir = Directory.systemTemp.createTempSync('a2ui-media-test'));
    tearDown(() => dir.deleteSync(recursive: true));

    ApiClient api(List<http.Request> seen, {int status = 200, String type = 'audio/wav'}) => ApiClient(
          baseUrl: 'https://harkroom.example.com',
          token: 't',
          httpClient: MockClient((req) async {
            seen.add(req);
            return http.Response.bytes(status == 200 ? [1, 2, 3, 4] : [], status, headers: {'content-type': type});
          }),
        );

    test('로그인 헤더로 받아 형식에 맞는 확장자 파일로 두고, 다시 부르면 받지 않는다', () async {
      final seen = <http.Request>[];
      final a = api(seen);
      final f = await a2uiMediaFile(a, _id, dir: dir);
      expect(f.path, endsWith('/$_id.wav'));
      expect(await f.readAsBytes(), [1, 2, 3, 4]);
      expect(seen.single.url.toString(), 'https://harkroom.example.com/attachments/$_id');
      expect(seen.single.headers['authorization'], 'Bearer t');
      expect(dir.listSync().where((e) => e.path.endsWith('.part')), isEmpty);
      final again = await a2uiMediaFile(a, _id, dir: dir);
      expect(again.path, f.path);
      expect(seen, hasLength(1));
    });

    test('형식 → 확장자: m4a·mp4·매개변수 붙은 형식', () async {
      for (final (type, ext) in [('audio/mp4', 'm4a'), ('video/mp4', 'mp4'), ('audio/mpeg; charset=x', 'mp3')]) {
        final d = Directory.systemTemp.createTempSync('a2ui-media-ext');
        final f = await a2uiMediaFile(api([], type: type), _id, dir: d);
        expect(f.path, endsWith('.$ext'), reason: type);
        d.deleteSync(recursive: true);
      }
    });

    test('재생 표 밖 형식(octet-stream·html)은 파일을 만들지 않고 실패', () async {
      for (final type in ['application/octet-stream', 'text/html']) {
        await expectLater(a2uiMediaFile(api([], type: type), _id, dir: dir), throwsA(isA<A2uiMediaUnsupported>()));
      }
      expect(dir.listSync(), isEmpty);
    });

    test('403 이면 ApiError, 파일 없음', () async {
      await expectLater(a2uiMediaFile(api([], status: 403), _id, dir: dir), throwsA(isA<ApiError>()));
      expect(dir.listSync(), isEmpty);
    });

    test('경로 글자가 든 id 는 받지 않는다', () async {
      final seen = <http.Request>[];
      await expectLater(a2uiMediaFile(api(seen), '../x', dir: dir), throwsArgumentError);
      expect(seen, isEmpty);
    });
  });

}
