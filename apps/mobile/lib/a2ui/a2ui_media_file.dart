/// A2UI Video·AudioPlayer 첨부를 재생기에 넘길 **로컬 파일**로 받는다.
///
/// 왜 파일인가: iOS 재생기(AVPlayer)는 http 주소를 직접 열면 먼저 `Range: bytes=0-1` 을 보내고 206 을 요구한다.
/// 서버 `/attachments/:id` 는 Range 를 모르고 200 전체를 내므로 AVPlayer 가 「Operation Stopped」(-11850,
/// 밑 원인 -12939)로 멈춘다 — 데스크톱은 바이트를 통째로 받아 blob 주소로 열어서 같은 첨부가 재생된다.
/// 파일로 열 때는 AVPlayer 가 **확장자**로 형식을 고른다(확장자가 없거나 `.bin` 이면 -11828 Cannot Open).
/// 그래서 답의 `content-type` 을 재생 가능한 확장자로 바꾸고, 표에 없는 형식은 받지 않는다.
library;

import 'dart:io';

import '../api/api_client.dart';

/// 답의 형식 → 파일 확장자. 서버가 영상·소리로 내는 형식(`sniff_media`·업로드 표)과 맞춘다.
const Map<String, String> a2uiMediaExtension = {
  'video/mp4': 'mp4',
  'video/quicktime': 'mov',
  'video/webm': 'webm',
  'video/x-m4v': 'm4v',
  'audio/mp4': 'm4a',
  'audio/x-m4a': 'm4a',
  'audio/m4a': 'm4a',
  'audio/wav': 'wav',
  'audio/x-wav': 'wav',
  'audio/wave': 'wav',
  'audio/mpeg': 'mp3',
  'audio/mp3': 'mp3',
  'audio/aac': 'aac',
  'audio/ogg': 'ogg',
  'audio/flac': 'flac',
  'audio/x-flac': 'flac',
};

/// 받을 수 없는 형식(재생 표 밖) — 「첨부를 받지 못했습니다」로 간다.
class A2uiMediaUnsupported implements Exception {
  A2uiMediaUnsupported(this.contentType);
  final String contentType;
  @override
  String toString() => 'A2uiMediaUnsupported($contentType)';
}

/// 받은 파일을 두는 곳. 앱 임시 폴더 아래 한 칸 — OS 가 비울 수 있고, 첨부는 id 마다 내용이 바뀌지 않아 다시 쓴다.
Directory a2uiMediaDir() => Directory('${Directory.systemTemp.path}/a2ui-media');

final Map<String, Future<File>> _inFlight = {};

/// [attachmentId] 를 받아 확장자 붙은 파일로 둔다. 이미 받은 파일이 있으면 그것을 준다.
/// 같은 첨부를 동시에 두 칸이 누르면 한 번만 받는다. 반쯤 받은 파일은 `.part` 로 두었다가 끝나면 옮긴다.
Future<File> a2uiMediaFile(ApiClient api, String attachmentId, {Directory? dir}) {
  final root = dir ?? a2uiMediaDir();
  final key = '${root.path}|$attachmentId';
  // whenComplete 는 콜백이 돌려준 Future 를 기다린다 — remove 가 돌려주는 「자기 자신」을 기다리면 영영 안 끝나므로 블록으로 쓴다.
  return _inFlight[key] ??= _fetch(api, attachmentId, root).whenComplete(() {
    _inFlight.remove(key);
  });
}

Future<File> _fetch(ApiClient api, String attachmentId, Directory root) async {
  // id 는 서버가 준 uuid 다 — 그래도 파일 이름에 들어가므로 경로 글자를 막는다.
  if (!RegExp(r'^[A-Za-z0-9-]{1,64}$').hasMatch(attachmentId)) {
    throw ArgumentError.value(attachmentId, 'attachmentId');
  }
  if (await root.exists()) {
    await for (final e in root.list()) {
      if (e is File && e.uri.pathSegments.last.startsWith('$attachmentId.') && !e.path.endsWith('.part')) {
        if (await e.length() > 0) return e;
      }
    }
  } else {
    await root.create(recursive: true);
  }
  final (ct, body) = await api.attachmentStream(attachmentId);
  final ext = a2uiMediaExtension[ct];
  if (ext == null) {
    // 흐름을 비워 연결을 돌려준다.
    await body.drain<void>();
    throw A2uiMediaUnsupported(ct);
  }
  final part = File('${root.path}/$attachmentId.$ext.part');
  try {
    final sink = part.openWrite();
    try {
      await sink.addStream(body);
    } finally {
      await sink.close();
    }
    return await part.rename('${root.path}/$attachmentId.$ext');
  } catch (_) {
    if (await part.exists()) await part.delete();
    rethrow;
  }
}
