import { useEffect, useState } from 'react';
import { watchResponseTime, type ResponseTime, type ResponseTimeSource } from '../lib/responseTime';

/** 이 줄이 화면에 있는 동안만 잰다. 끊기거나 다시 붙으면(`connected`) 앞 값을 버리고 처음부터 잰다. */
export function useResponseTime(source: ResponseTimeSource, connected: boolean): ResponseTime {
  const [time, setTime] = useState<ResponseTime>({ state: 'measuring' });
  useEffect(() => watchResponseTime(source, connected, setTime), [source, connected]);
  return time;
}
