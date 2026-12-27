// A2UI v8 — Image(표준 기본 카탈로그 Image, url 대신 첨부 id). 바이트는 기존 첨부 받기 길(fetchAttachment)로만.
import { describe, it, expect, afterEach, beforeEach, vi } from 'vitest';
import { render, screen, cleanup, waitFor } from '@testing-library/react';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { A2UI_IMAGE_SIZES, HARKROOM_A2UI_CATALOG_ID, type A2uiComponent } from '@harkroom/shared/a2ui';
import { A2uiPicture } from '../src/components/A2uiPicture';
import { rowKindOf } from '../src/components/A2uiRow';
import { setController, type Controller } from '../src/state/controller';

const AID = '3f2a9c1e-5b7d-4e8f-a1b2-c3d4e5f60718';

function payload(components: A2uiComponent[]): unknown[] {
  return [
    { version: '1.0', createSurface: { surfaceId: 's1', catalogId: HARKROOM_A2UI_CATALOG_ID } },
    { version: '1.0', updateComponents: { surfaceId: 's1', components } },
  ];
}

let fetchAttachment: ReturnType<typeof vi.fn>;
beforeEach(() => {
  fetchAttachment = vi.fn(async () => new Blob([new Uint8Array([1, 2, 3])], { type: 'image/png' }));
  setController({ fetchAttachment } as unknown as Controller);
  let n = 0;
  globalThis.URL.createObjectURL = vi.fn(() => `blob:test/${++n}`);
  globalThis.URL.revokeObjectURL = vi.fn();
});
afterEach(cleanup);

describe('Image (v8)', () => {
  it('box sizes are the shared cases.json imageSizes table', () => {
    const table = JSON.parse(readFileSync(join(import.meta.dirname, '../../shared/a2ui/cases.json'), 'utf8'));
    const { _comment: _c, ...sizes } = table.imageSizes;
    expect(sizes).toEqual(JSON.parse(JSON.stringify(A2UI_IMAGE_SIZES)));
  });

  it('fetches through the attachment route only, draws alt text and a fixed-height box', async () => {
    render(
      <A2uiPicture
        ui={payload([{ id: 'root', component: 'Image', attachmentId: AID, description: 'Build time chart', fit: 'cover' }])}
      />,
    );
    expect(screen.queryByTestId('a2ui-rejected')).toBeNull();
    const box = screen.getByTestId('a2ui-image-root');
    // 그림이 오기 전에도 상자 높이가 정해져 있다(줄 높이가 바뀌지 않는다).
    expect(box.style.height).toBe('200px');
    // 폭도 px 고정(그림 비율로 넓어지지 않는다), 칸보다 넓으면 칸 폭.
    expect(box.style.width).toBe('360px');
    expect(box.style.maxWidth).toBe('100%');
    const img = await waitFor(() => screen.getByAltText('Build time chart') as HTMLImageElement);
    expect(img.getAttribute('src')).toMatch(/^blob:test\//);
    expect(img.style.objectFit).toBe('cover');
    expect(fetchAttachment).toHaveBeenCalledWith(AID);
  });

  it('large and header boxes are 560px wide, capped at the cell', () => {
    for (const [variant, height] of [['largeFeature', '320px'], ['header', '160px']] as const) {
      cleanup();
      render(<A2uiPicture ui={payload([{ id: 'root', component: 'Image', attachmentId: AID, description: 'a', variant }])} />);
      const box = screen.getByTestId('a2ui-image-root');
      expect(box.style.width).toBe('560px');
      expect(box.style.height).toBe(height);
      expect(box.style.maxWidth).toBe('100%');
    }
  });

  it('avatar is a 40×40 circle and defaults fit to the standard fill', async () => {
    render(<A2uiPicture ui={payload([{ id: 'root', component: 'Image', attachmentId: AID, description: 'a', variant: 'avatar' }])} />);
    const box = screen.getByTestId('a2ui-image-root');
    expect(box.style.width).toBe('40px');
    expect(box.style.height).toBe('40px');
    expect(box.className).toContain('rounded-full');
    const img = await waitFor(() => screen.getByAltText('a') as HTMLImageElement);
    expect(img.style.objectFit).toBe('fill');
  });

  it('a failed fetch keeps the box and shows the alt text, never a broken image', async () => {
    fetchAttachment.mockRejectedValueOnce(new Error('403'));
    render(
      <A2uiPicture
        ui={payload([{ id: 'root', component: 'Image', attachmentId: '7b8c9d0e-1f2a-4b3c-8d4e-5f6a7b8c9d0e', description: 'Alt here' }])}
      />,
    );
    await waitFor(() => expect(screen.getByText('Alt here')).toBeTruthy());
    expect(screen.queryByRole('img', { name: 'Alt here' })).toBeTruthy();
    expect(document.querySelector('img')).toBeNull();
  });

  it('a url field (external address) is refused before drawing — no fetch', () => {
    render(
      <A2uiPicture
        ui={payload([{ id: 'root', component: 'Image', attachmentId: AID, description: 'a', url: 'https://evil.example.net/x.png' } as A2uiComponent])}
      />,
    );
    expect(screen.getByTestId('a2ui-rejected')).toBeTruthy();
    expect(fetchAttachment).not.toHaveBeenCalled();
  });

  it('Row cell width: fixed variants take their own width, filling ones the status minimum', () => {
    const shape = () => 'text';
    expect(rowKindOf({ component: 'Image', variant: 'avatar' }, () => undefined, shape)).toEqual({ full: false, min: 40, button: false });
    expect(rowKindOf({ component: 'Image', variant: 'header' }, () => undefined, shape)).toEqual({ full: false, min: 160, button: false });
    expect(rowKindOf({ component: 'Image' }, () => undefined, shape)).toEqual({ full: false, min: 160, button: false });
  });
});
