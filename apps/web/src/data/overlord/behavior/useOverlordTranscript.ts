/* @layer renderer-app @kind logic */
import { useEffect, useState } from 'react';
import type { Dispatch, SetStateAction } from 'react';
import { errorMessage } from '../../api';
import { openLineStream } from '../open-line-stream';
import { OPENING_LINES } from '../overlord.constants';
import type { TranscriptFeed, TranscriptLine } from '../overlord-transcript.type';
import { readTranscript } from '../read-transcript';

const appendTo = (set: Dispatch<SetStateAction<TranscriptLine[]>>) => (line: TranscriptLine) => {
  set((held) => [...held, line]);
};

const useOverlordTranscript = (sessionId: string | null): TranscriptFeed => {
  const [lines, setLines] = useState<TranscriptLine[]>([]);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    let close = () => {};
    readTranscript(0, OPENING_LINES).then(
      (page) => {
        if (!live) return;
        const held = page.lines ?? [];
        const first = page.next - held.length;
        setLines(held.map((event, at) => ({ index: first + at + 1, event })));
        setProblem(null);
        if (page.session) close = openLineStream(page.session, page.next, appendTo(setLines));
      },
      (failure: unknown) => {
        if (live) setProblem(errorMessage(failure));
      },
    );
    return () => {
      live = false;
      close();
    };
  }, [sessionId]);

  return { lines, problem };
};

export { useOverlordTranscript };
