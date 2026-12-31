# Several agents at the same moment

Each round: K tasks, K agents started together in K copies of the same commit, results merged in the order given. **Alone**: tasks whose hidden checks pass on that agent's own result. **Merged**: tasks whose hidden checks pass on the merged project. A merge with conflicts is undone and left out.

| Stack | Model | Tasks | Solved alone | Merge conflicts | Solved after merging | Wall time | Cost |
|---|---|---|---|---|---|---|---|
| kumi | reference:solution | 5 | 5 | 0 | 5 | 0 s | – |
| hono | reference:solution | 5 | 5 | 3 | 2 | 0 s | – |

## Per task

| Stack | Model | Task | Alone | Merge | After merging |
|---|---|---|---|---|---|
| kumi | reference:solution | create-invoice | solved | clean | solved |
| kumi | reference:solution | delete-line | solved | clean | solved |
| kumi | reference:solution | copy-lines | solved | clean | solved |
| kumi | reference:solution | customers-page | solved | clean | solved |
| kumi | reference:solution | payments | solved | clean | solved |
| hono | reference:solution | create-invoice | solved | clean | solved |
| hono | reference:solution | delete-line | solved | conflict (src/invoices.ts) | not solved: delete: answers 200 with the invoice and its new total; delete: the line is gone and the others are not |
| hono | reference:solution | copy-lines | solved | conflict (src/invoices.ts) | not solved: copy: answers 200 with the invoice, the number copied and the new total; copy: the lines are appended in the same order |
| hono | reference:solution | customers-page | solved | clean | solved |
| hono | reference:solution | payments | solved | conflict (src/invoices.ts) | not solved: paying: a first payment; paying: a second payment adds up |
