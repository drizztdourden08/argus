/* @layer renderer-app @kind logic */
import { PORTFOLIO_SCOPE, useOptionalDoc } from '../../../../data/react';
import type { AccountsStatus } from '../../../../data/types';
import { ACCOUNTS_STATUS_COLL, STATUS_DOC } from '../next.constants';
import type { NextFeed } from '../next.type';

const useNextFeed = (): NextFeed => ({ status: useOptionalDoc<AccountsStatus>(PORTFOLIO_SCOPE, ACCOUNTS_STATUS_COLL, STATUS_DOC) });

export { useNextFeed };
