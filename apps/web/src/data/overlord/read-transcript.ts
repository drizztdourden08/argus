/* @layer renderer-app @kind logic */
import { apiRequest, queryString } from '../api';
import type { TranscriptPage } from './overlord-transcript.type';

const readTranscript = (after: number, tail: number): Promise<TranscriptPage> =>
  apiRequest<TranscriptPage>(`/api/overlord/transcript${queryString({ after, tail })}`);

export { readTranscript };
