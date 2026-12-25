/// 소유자 확인 카드 — 소유자 아닌 사람이 시킨 일이 소유자의 비밀을 읽거나 외부 API 를 부르려 할 때 선다.
/// 카드 데이터에는 이름·주소가 없다. 소유자의 앱만 [OwnerApprovalView] 를 따로 받는다.
library;

class OwnerAsk {
  const OwnerAsk({
    required this.secret,
    required this.agentId,
    required this.ownerId,
    required this.askerId,
    required this.status,
    this.decidedBy,
    this.decidedAt,
    this.grantExpiresAt,
    this.usedAt,
  });

  /// 비밀이면 참, 외부 API 면 거짓.
  final bool secret;
  final String agentId;
  final String ownerId;
  final String askerId;
  final String status;
  final String? decidedBy;
  final DateTime? decidedAt;
  final DateTime? grantExpiresAt;
  final DateTime? usedAt;

  bool get pending => status == 'pending';

  static OwnerAsk? read(Map<String, Object?> meta) {
    final p = meta['permissionRequest'];
    if (p is! Map || (p['kind'] != 'secret' && p['kind'] != 'api')) return null;
    String? s(String k) => p[k] is String && (p[k] as String).isNotEmpty ? p[k] as String : null;
    DateTime? d(String k) => DateTime.tryParse(s(k) ?? '');
    return OwnerAsk(
      secret: p['kind'] == 'secret',
      agentId: s('agentId') ?? '',
      ownerId: s('ownerAccountId') ?? '',
      askerId: s('askerAccountId') ?? '',
      status: s('status') ?? 'pending',
      decidedBy: s('decidedBy'),
      decidedAt: d('decidedAt'),
      grantExpiresAt: d('grantExpiresAt'),
      usedAt: d('usedAt'),
    );
  }
}

/// 소유자에게만 오는 내용(`GET /owner-approvals/:id`). [query] 는 질의 칸 이름이고 값은 서버가 가린다(이름을 못 보이면 null).
class OwnerApprovalView {
  const OwnerApprovalView({required this.name, required this.digest, this.method, this.url, this.query = const []});

  final String name;
  final String digest;
  final String? method;
  final String? url;
  final List<String?> query;

  factory OwnerApprovalView.fromJson(Map<String, Object?> j) => OwnerApprovalView(
        name: j['name'] as String,
        digest: j['digest'] as String,
        method: j['method'] as String?,
        url: j['url'] as String?,
        query: [for (final q in (j['query'] as List?) ?? const []) q as String?],
      );
}
