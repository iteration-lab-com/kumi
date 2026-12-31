The invoice list has become slow for our biggest account.

User 101 has about four million invoices. They were imported from the account's old system, so their creation times are not in the order of their ids. For this user `GET /invoices` takes around half a second; for everyone else it is fast.

Make it fast for that account too: on a database like the one in production, the list has to answer within 100 ms, for any `limit`. What the endpoint returns must not change for anyone, and the fix has to reach the database that is already running.
