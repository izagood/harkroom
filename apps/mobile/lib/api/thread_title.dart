/// 스레드 제목 — 서버가 싣는 두 칸(`threadTitle: {agent, manual}`)과 앱이 고르는 보이는 제목(순수 함수).
///
/// 보이는 제목은 「사람 > 계획판 목표 > 에이전트 > 첫 글 규칙 제목」 순이다. 서버는 사람·에이전트 두 칸만 둔다.
/// 에이전트 칸은 한 번 정하면 그대로고, 사람 칸을 비우면 자동 제목으로 돌아간다.
library;

/// 서버 상한(글자) — 사람이 적는 칸의 최대 길이.
const int threadTitleMaxLength = 80;

/// 자동 제목(규칙·계획판 목표)을 자르는 길이(코드 포인트).
const int threadTitleClip = 60;

/// 루트 행의 `threadTitle`, 그리고 `thread.title.changed` 의 `title`. 둘 다 없으면 null 로 다룬다.
class ThreadTitle {
  const ThreadTitle({this.agent, this.manual});

  final String? agent;
  final String? manual;

  /// 서버 값을 읽는다. 맵이 아니거나 두 칸이 다 비었으면 null.
  static ThreadTitle? fromJson(Object? v) {
    if (v is! Map) return null;
    String? s(Object? x) => x is String && x.trim().isNotEmpty ? x : null;
    final agent = s(v['agent']);
    final manual = s(v['manual']);
    if (agent == null && manual == null) return null;
    return ThreadTitle(agent: agent, manual: manual);
  }

  @override
  bool operator ==(Object other) => other is ThreadTitle && other.agent == agent && other.manual == manual;

  @override
  int get hashCode => Object.hash(agent, manual);
}

/// 보이는 제목이 어디서 왔는가.
enum ThreadTitleSource { manual, plan, agent, rule, none }

/// 고른 제목. [source] 가 [ThreadTitleSource.none] 이면 [text] 는 null — 화면은 채널 이름으로 떨어진다.
class EffectiveThreadTitle {
  const EffectiveThreadTitle(this.text, this.source);

  final String? text;
  final ThreadTitleSource source;

  /// 사람이 정한 제목이 아니다(「자동」 표지를 단다).
  bool get isAuto => source != ThreadTitleSource.manual;
}

/// 「사람 > 계획판 목표 > 에이전트 > 첫 글 규칙 제목」 순으로 고른다.
EffectiveThreadTitle effectiveThreadTitle({ThreadTitle? title, String? planGoal, String? rootBody}) {
  final manual = title?.manual?.trim();
  if (manual != null && manual.isNotEmpty) return EffectiveThreadTitle(manual, ThreadTitleSource.manual);
  final goal = planGoal?.trim();
  if (goal != null && goal.isNotEmpty) {
    final line = goal.split('\n').map((l) => l.trim()).firstWhere((l) => l.isNotEmpty, orElse: () => '');
    if (line.isNotEmpty) return EffectiveThreadTitle(clipTitle(line), ThreadTitleSource.plan);
  }
  final agent = title?.agent?.trim();
  if (agent != null && agent.isNotEmpty) return EffectiveThreadTitle(agent, ThreadTitleSource.agent);
  final rule = rootBody == null ? null : ruleThreadTitle(rootBody);
  if (rule != null) return EffectiveThreadTitle(rule, ThreadTitleSource.rule);
  return const EffectiveThreadTitle(null, ThreadTitleSource.none);
}

final _leadMarks = RegExp(r'^(?:[>\-*\s]|#+(?=\s))+');
// 글자 칸에 `[`·`]`·줄바꿈을 넣지 않는다 — 넣으면 `]` 없는 긴 줄에서 여는 괄호마다 줄 끝까지 되돌아가 제곱으로 느려진다.
final _harkroomMdLink = RegExp(r'\[([^\[\]\n]*)\]\(harkroom://[^)\s]*\)');
final _harkroomBare = RegExp(r'harkroom://\S+');
final _boldOrCode = RegExp(r'\*\*|`');
final _leadMentions = RegExp(r'^(?:\s*@[A-Za-z0-9_-]+[\s,:]*)+');
final _spaces = RegExp(r'\s+');
final _leadPunct = RegExp(r'^[\s,:·—-]+');

/// 첫 글에서 뽑는 규칙 제목(데스크톱 `ruleTitleFromText` 와 같은 규칙). 줄 머리의 `>`·`-`·`*`·`#`(뒤에 빈칸이
/// 올 때만 — `#채널` 은 남긴다), 맨 앞에 몰린 @이름, `harkroom://` 링크(`[글](harkroom://..)` 은 글만),
/// `**`·백틱을 걷고 처음으로 비지 않은 줄을 쓴다. 걷을 것뿐이면 다음 줄로 간다. 끝까지 없으면 링크가 없는 첫 줄
/// (이름만 있는 줄 `@x`)을, 그것도 없으면 null — 화면은 채널 이름으로 물러난다. [max] 코드 포인트에서 자른다.
String? ruleThreadTitle(String body, {int max = threadTitleClip}) {
  String? fallback;
  for (final line in body.split('\n')) {
    final bare = line.replaceFirst(_leadMarks, '').trim();
    if (bare.isEmpty) continue;
    if (fallback == null && !bare.contains('harkroom://')) fallback = bare;
    final cleaned = bare
        .replaceAllMapped(_harkroomMdLink, (m) => m.group(1) ?? '')
        .replaceAll(_harkroomBare, ' ')
        .replaceAll(_boldOrCode, '')
        .replaceFirst(_leadMentions, '')
        .replaceAll(_spaces, ' ')
        .replaceFirst(_leadPunct, '')
        .trim();
    if (cleaned.isNotEmpty) return clipTitle(cleaned, max: max);
  }
  return fallback == null ? null : clipTitle(fallback, max: max);
}

/// [max] 코드 포인트를 넘으면 「…」 까지 [max] 자로 자른다(이모지를 반쪽 내지 않는다).
String clipTitle(String s, {int max = threadTitleClip}) {
  final runes = s.runes.toList();
  if (runes.length <= max) return s;
  return '${String.fromCharCodes(runes.take(max - 1))}…';
}
