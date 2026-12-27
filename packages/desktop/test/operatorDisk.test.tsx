import { describe, expect, it } from 'vitest';
import { DISK_LOW_BYTES, DISK_TIGHT_BYTES, operatorDisk } from '../src/lib/operatorDisk';

const st = (freeBytes: number, totalBytes = 500 * 1024 ** 3) => ({ turns: { running: 0, max: null }, disk: { freeBytes, totalBytes } });

describe('operatorDisk', () => {
  it('칸이 없으면 null — 0 과 모름을 섞지 않는다', () => {
    expect(operatorDisk(null)).toBeNull();
    expect(operatorDisk({ turns: { running: 0, max: null } })).toBeNull();
  });
  it('6 GB 밑은 tight, 1 GB 밑은 low', () => {
    expect(operatorDisk(st(DISK_TIGHT_BYTES))?.level).toBe('ok');
    expect(operatorDisk(st(DISK_TIGHT_BYTES - 1))?.level).toBe('tight');
    expect(operatorDisk(st(DISK_LOW_BYTES))?.level).toBe('tight');
    expect(operatorDisk(st(DISK_LOW_BYTES - 1))?.level).toBe('low');
    expect(operatorDisk(st(0))?.level).toBe('low');
  });
});
