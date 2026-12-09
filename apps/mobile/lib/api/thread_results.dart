import 'models.dart';

/// s132 E — 스레드 결과물 한 줄의 갈래(서버 `result.kind`). 모르는 값은 그 줄을 버린다.
enum ThreadResultKind { artifact, ask, merge, report }

/// 결과물 줄이 실은 미리보기 버전 하나(서버 `result.artifacts[]`).
class ThreadResultArtifact {
  const ThreadResultArtifact({required this.artifactId, required this.version, required this.latestVersion, required this.isLatest});

  final String artifactId;
  final int version;
  final int latestVersion;
  final bool isLatest;

  static ThreadResultArtifact? fromJson(Object? j) {
    if (j is! Map) return null;
    final id = j['artifactId'];
    final v = j['version'];
    if (id is! String || v is! num) return null;
    final latest = j['latestVersion'];
    return ThreadResultArtifact(
      artifactId: id,
      version: v.toInt(),
      latestVersion: latest is num ? latest.toInt() : v.toInt(),
      isLatest: j['isLatest'] == true,
    );
  }
}

/// 결과물 한 줄 — 보통 스레드 글 행 + `result`.
class ThreadResultRow {
  const ThreadResultRow({required this.message, required this.kind, this.artifacts = const []});

  final MessageRow message;
  final ThreadResultKind kind;
  final List<ThreadResultArtifact> artifacts;

  static ThreadResultRow? fromJson(Object? j) {
    if (j is! Map) return null;
    final map = Map<String, Object?>.from(j);
    final result = map['result'];
    if (result is! Map) return null;
    final kindName = result['kind'];
    ThreadResultKind? kind;
    for (final k in ThreadResultKind.values) {
      if (k.name == kindName) kind = k;
    }
    if (kind == null) return null;
    final arts = result['artifacts'];
    return ThreadResultRow(
      message: MessageRow.fromJson(map),
      kind: kind,
      artifacts: arts is List ? arts.map(ThreadResultArtifact.fromJson).whereType<ThreadResultArtifact>().toList(growable: false) : const [],
    );
  }
}

/// `GET /channels/{c}/threads/{root}/results` 한 페이지. 행은 오름차순, 답글만.
class ThreadResultsPage {
  const ThreadResultsPage({required this.rows, required this.hasMore, this.nextBefore});

  final List<ThreadResultRow> rows;
  final bool hasMore;
  final int? nextBefore;

  static ThreadResultsPage fromJson(Map<String, Object?> j) {
    final list = j['messages'];
    final next = j['nextBefore'];
    return ThreadResultsPage(
      rows: list is List ? list.map(ThreadResultRow.fromJson).whereType<ThreadResultRow>().toList(growable: false) : const [],
      hasMore: j['hasMore'] == true,
      nextBefore: next is num ? next.toInt() : null,
    );
  }
}
