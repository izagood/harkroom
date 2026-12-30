/// 설정 변경 승인 카드 — 맡긴 에이전트의 변경 가운데 사람이 정해야 하는 것에 선다.
/// 카드 데이터에는 값이 없다. 정하는 사람의 앱만 [SettingApprovalView] 를 따로 받는다.
library;

import 'dart:math';
import 'dart:typed_data';

class SettingAsk {
  const SettingAsk({
    required this.agentId,
    required this.ownerId,
    required this.status,
    this.closeReason,
    this.decidedBy,
    this.decidedAt,
  });

  final String agentId;

  /// 정하는 사람 — 이 에이전트에게 설정 변경을 맡긴 사람.
  final String ownerId;
  final String status;
  final String? closeReason;
  final String? decidedBy;
  final DateTime? decidedAt;

  bool get pending => status == 'pending';

  static SettingAsk? read(Map<String, Object?> meta) {
    final p = meta['permissionRequest'];
    if (p is! Map || p['kind'] != 'setting') return null;
    String? s(String k) => p[k] is String && (p[k] as String).isNotEmpty ? p[k] as String : null;
    return SettingAsk(
      agentId: s('agentId') ?? '',
      ownerId: s('ownerAccountId') ?? '',
      status: s('status') ?? 'pending',
      closeReason: s('obsoleteReason'),
      decidedBy: s('decidedBy'),
      decidedAt: DateTime.tryParse(s('decidedAt') ?? ''),
    );
  }
}

class SettingField {
  const SettingField({required this.name, this.before, this.after, this.beforeWithheld = false});

  final String name;
  final Object? before;
  final Object? after;
  final bool beforeWithheld;
}

class SettingChange {
  const SettingChange({required this.action, required this.name, required this.fields, this.speaksAsMe = false, this.confirmsSkill = false});

  final String action;
  final String name;
  final List<SettingField> fields;

  bool get deletes => action == 'agent.deleted' || deletesAutomation || deletesSkill;
  bool get deletesAutomation => action == 'automation.deleted';
  bool get deletesSkill => action == 'skill.deleted';
  bool get isSkill => action.startsWith('skill.');

  /// 승인하면 이 자동화의 글이 승인한 사람 이름으로 나간다. 에이전트가 쓴 본문을 고치는 것이면 서버가 싣지 않는다.
  final bool speaksAsMe;

  /// 승인하면 이 스킬의 본문을 확인한 것이 된다. 확인되지 않은 본문에서 고치는 것이면 서버가 싣지 않는다.
  final bool confirmsSkill;

  factory SettingChange.fromJson(Map<String, Object?> j) => SettingChange(
        action: j['action'] as String,
        name: j['name'] as String,
        speaksAsMe: j['speaksAsOwner'] == true,
        confirmsSkill: j['confirmsSkill'] == true,
        fields: [
          for (final e in ((j['fields'] as Map?) ?? const {}).entries)
            SettingField(
              name: e.key as String,
              before: (e.value as Map)['before'],
              after: (e.value as Map)['after'],
              beforeWithheld: (e.value as Map)['beforeWithheld'] == true,
            ),
        ],
      );
}

/// 지우면 함께 사라지는 것. 세지 못한 수는 null 이다.
class SettingLosses {
  const SettingLosses({this.memories, this.tokens, this.secretGrants, this.reservations, this.automations, this.others = 0});

  final int? memories;
  final int? tokens;
  final int? secretGrants;
  final int? reservations;
  final List<String>? automations;
  final int others;

  factory SettingLosses.fromJson(Map<String, Object?> j) {
    final a = j['automations'];
    return SettingLosses(
      memories: j['memories'] as int?,
      tokens: j['tokens'] as int?,
      secretGrants: j['secretGrants'] as int?,
      reservations: j['reservations'] as int?,
      automations: a is Map ? [for (final n in a['names'] as List) n as String] : null,
      others: a is Map ? a['others'] as int : 0,
    );
  }
}

/// 정하는 사람에게만 오는 내용(`GET /setting-approvals/:id`). 비밀은 서버가 가린다.
class SettingApprovalView {
  const SettingApprovalView({required this.digest, required this.why, required this.changes, required this.paused, this.losses});

  final String digest;
  final List<String> why;
  final List<SettingChange> changes;
  final int paused;
  final SettingLosses? losses;

  factory SettingApprovalView.fromJson(Map<String, Object?> j) => SettingApprovalView(
        digest: j['digest'] as String,
        why: [for (final w in j['why'] as List) w as String],
        changes: [for (final c in j['changes'] as List) SettingChange.fromJson((c as Map).cast<String, Object?>())],
        paused: (j['pausedSecretGrants'] as int?) ?? 0,
        losses: j['losses'] is Map ? SettingLosses.fromJson((j['losses'] as Map).cast<String, Object?>()) : null,
      );
}

/// 줄 단위로 견준 결과. [lines] 는 바뀐 줄(`− `·`+ `)이고, 이어진 안 바뀐 줄은 수만 적은 한 줄로 접는다.
class LineDiff {
  const LineDiff({required this.lines, required this.total, required this.added, required this.removed});

  final List<String> lines;
  final int total;
  final int added;
  final int removed;
}

/// 이보다 큰 비교는 하지 않고 사이를 통째로 지움·더함으로 적는다.
const _maxCells = 1000000;

LineDiff changedLines(String before, String after, String Function(int count) same) {
  final a = before.isEmpty ? const <String>[] : before.split('\n');
  final b = after.isEmpty ? const <String>[] : after.split('\n');
  var head = 0;
  while (head < a.length && head < b.length && a[head] == b[head]) {
    head++;
  }
  var tail = 0;
  while (tail < a.length - head && tail < b.length - head && a[a.length - 1 - tail] == b[b.length - 1 - tail]) {
    tail++;
  }
  final x = a.sublist(head, a.length - tail);
  final y = b.sublist(head, b.length - tail);
  final w = y.length + 1;
  final small = x.length * y.length <= _maxCells;
  // left[i * w + j]: x[i..] 와 y[j..] 에 차례대로 함께 있는 줄 수.
  final left = Uint32List(small ? (x.length + 1) * w : 0);
  if (small) {
    for (var i = x.length - 1; i >= 0; i--) {
      for (var j = y.length - 1; j >= 0; j--) {
        left[i * w + j] = x[i] == y[j] ? left[(i + 1) * w + j + 1] + 1 : max(left[(i + 1) * w + j], left[i * w + j + 1]);
      }
    }
  }
  final lines = <String>[];
  var run = head;
  void fold() {
    if (run > 0) lines.add('… ${same(run)}');
    run = 0;
  }

  var i = 0;
  var j = 0;
  var added = 0;
  var removed = 0;
  while (i < x.length || j < y.length) {
    if (small && i < x.length && j < y.length && x[i] == y[j]) {
      run++;
      i++;
      j++;
    } else if (i < x.length && (!small || j >= y.length || left[(i + 1) * w + j] >= left[i * w + j + 1])) {
      fold();
      lines.add('− ${x[i++]}');
      removed++;
    } else {
      fold();
      lines.add('+ ${y[j++]}');
      added++;
    }
  }
  run += tail;
  fold();
  return LineDiff(lines: lines, total: a.length, added: added, removed: removed);
}
