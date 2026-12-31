import { mutation, query, type MutationCtx, type QueryCtx } from "./_generated/server";
import { internal } from "./_generated/api";
import { ConvexError, v } from "convex/values";
import type { Id } from "./_generated/dataModel";

async function requireMember(
  ctx: QueryCtx | MutationCtx,
  email: string,
  teamId: Id<"teams">,
) {
  const user = await ctx.db
    .query("users")
    .withIndex("by_email", (q) => q.eq("email", email))
    .unique();
  if (!user) {
    throw new ConvexError({ code: 401, message: "Unauthorized" });
  }
  const membership = await ctx.db
    .query("teamMembers")
    .withIndex("by_team_user", (q) => q.eq("teamId", teamId).eq("userId", user._id))
    .unique();
  if (!membership) {
    throw new ConvexError({ code: 404, message: "Not found" });
  }
  return { user, role: membership.role };
}

export const bootstrapStarter = mutation({
  args: {},
  handler: async (ctx) => {
    const existing = await ctx.db
      .query("teams")
      .withIndex("by_slug", (q) => q.eq("slug", "acme"))
      .unique();
    if (existing) {
      const board = await ctx.db
        .query("boards")
        .withIndex("by_team", (q) => q.eq("teamId", existing._id))
        .first();
      const cols = board
        ? await ctx.db
            .query("columns")
            .withIndex("by_board_pos", (q) => q.eq("boardId", board._id))
            .collect()
        : [];
      const firstCard = board && cols[0]
        ? await ctx.db
            .query("cards")
            .withIndex("by_board_col_pos", (q) =>
              q.eq("boardId", board._id).eq("columnId", cols[0]!._id),
            )
            .first()
        : null;
      return {
        boardId: board!._id,
        columnIds: cols.map((c) => c._id),
        firstCardId: firstCard!._id,
      };
    }

    const now = Date.now();
    const acmeId = await ctx.db.insert("teams", { slug: "acme", name: "Acme Nordic ERP" });
    const globexId = await ctx.db.insert("teams", { slug: "globex", name: "Globex Holdings" });

    const adaId = await ctx.db.insert("users", {
      email: "ada@acme.test",
      name: "Ada Lindqvist",
      avatarColor: "#3b82f6",
    });
    const boId = await ctx.db.insert("users", {
      email: "bo@acme.test",
      name: "Bo Sorensen",
      avatarColor: "#10b981",
    });
    const claraId = await ctx.db.insert("users", {
      email: "clara@acme.test",
      name: "Clara Holm",
      avatarColor: "#a855f7",
    });
    const devonId = await ctx.db.insert("users", {
      email: "devon@globex.test",
      name: "Devon Mercer",
      avatarColor: "#f59e0b",
    });

    await ctx.db.insert("teamMembers", { teamId: acmeId, userId: adaId, role: "admin" });
    await ctx.db.insert("teamMembers", { teamId: acmeId, userId: boId, role: "member" });
    await ctx.db.insert("teamMembers", { teamId: acmeId, userId: claraId, role: "viewer" });
    await ctx.db.insert("teamMembers", { teamId: globexId, userId: devonId, role: "admin" });

    const boardId = await ctx.db.insert("boards", {
      teamId: acmeId,
      slug: "ops-q4",
      name: "Nordic Finance & Operations",
      latestSentAt: 0,
      latestVersion: 0,
    });

    const colSpecs = [
      { slug: "backlog", name: "Backlog", position: 0, wipLimit: 0 },
      { slug: "in_progress", name: "In Progress", position: 1, wipLimit: 6 },
      { slug: "review", name: "Review", position: 2, wipLimit: 4 },
      { slug: "done", name: "Done", position: 3, wipLimit: 0 },
    ];
    const columnIds: Id<"columns">[] = [];
    for (const c of colSpecs) {
      const cid = await ctx.db.insert("columns", {
        boardId,
        slug: c.slug,
        name: c.name,
        position: c.position,
        wipLimit: c.wipLimit,
        cardCount: 4,
      });
      columnIds.push(cid);
    }

    const priorities = ["urgent", "high", "medium", "low"] as const;
    const assignees = [adaId, boId, claraId];
    let firstCardId: Id<"cards"> | null = null;
    for (let i = 0; i < 16; i++) {
      const colIdx = i % 4;
      const pos = Math.floor(i / 4);
      const title = `ERP-${1001 + i} Nordic VAT & SEPA settlement batch #${i + 1}`;
      const description = `Cross-border Hamburg warehouse invoice reconciliation and compliance audit for Q4 cycle ${i + 1}.`;
      const cid = await ctx.db.insert("cards", {
        teamId: acmeId,
        boardId,
        columnId: columnIds[colIdx]!,
        title,
        description,
        searchText: `${title} ${description}`,
        priority: priorities[i % 4]!,
        assigneeId: assignees[i % 3],
        position: pos,
        version: 1,
        createdAt: now,
        updatedAt: now,
        clientSentAt: 0,
      });
      if (i === 0) firstCardId = cid;
    }

    return { boardId, columnIds, firstCardId: firstCardId! };
  },
});

export const getBoard = query({
  args: {
    email: v.string(),
    boardId: v.id("boards"),
    limitPerCol: v.optional(v.number()),
  },
  handler: async (ctx, args) => {
    const board = await ctx.db.get(args.boardId);
    if (!board) {
      throw new ConvexError({ code: 404, message: "Board not found" });
    }
    const { user, role } = await requireMember(ctx, args.email, board.teamId);
    const limit = Math.min(50, Math.max(1, args.limitPerCol ?? 25));

    const cols = await ctx.db
      .query("columns")
      .withIndex("by_board_pos", (q) => q.eq("boardId", board._id))
      .collect();

    const columnsWithCards = await Promise.all(
      cols.map(async (col) => {
        const cards = await ctx.db
          .query("cards")
          .withIndex("by_board_col_pos", (q) =>
            q.eq("boardId", board._id).eq("columnId", col._id),
          )
          .take(limit);
        return {
          ...col,
          cards,
        };
      }),
    );

    const totalCards = cols.reduce((sum, c) => sum + c.cardCount, 0);
    const recentAudit = await ctx.db
      .query("auditLog")
      .withIndex("by_board", (q) => q.eq("boardId", board._id))
      .order("desc")
      .take(10);
    const recentDispatches = await ctx.db
      .query("webhookDispatches")
      .withIndex("by_board", (q) => q.eq("boardId", board._id))
      .order("desc")
      .take(10);
    const presence = await ctx.db
      .query("boardPresence")
      .withIndex("by_board", (q) => q.eq("boardId", board._id))
      .collect();

    return {
      board,
      viewer: { id: user._id, name: user.name, role },
      totalCards,
      columns: columnsWithCards,
      recentAudit,
      recentDispatches,
      presence,
    };
  },
});

export const searchCards = query({
  args: {
    email: v.string(),
    boardId: v.id("boards"),
    q: v.string(),
    priority: v.optional(
      v.union(v.literal("low"), v.literal("medium"), v.literal("high"), v.literal("urgent")),
    ),
    limit: v.optional(v.number()),
  },
  handler: async (ctx, args) => {
    const board = await ctx.db.get(args.boardId);
    if (!board) {
      throw new ConvexError({ code: 404, message: "Board not found" });
    }
    await requireMember(ctx, args.email, board.teamId);
    const limit = Math.min(100, Math.max(1, args.limit ?? 25));

    const results = await ctx.db
      .query("cards")
      .withSearchIndex("search_title_desc", (sq) => {
        let base = sq.search("searchText", args.q).eq("boardId", args.boardId);
        if (args.priority) {
          base = base.eq("priority", args.priority);
        }
        return base;
      })
      .take(limit);

    return {
      count: results.length,
      items: results,
    };
  },
});

export const createCard = mutation({
  args: {
    email: v.string(),
    boardId: v.id("boards"),
    columnId: v.id("columns"),
    title: v.string(),
    description: v.optional(v.string()),
    priority: v.optional(
      v.union(v.literal("low"), v.literal("medium"), v.literal("high"), v.literal("urgent")),
    ),
    clientSentAt: v.optional(v.number()),
  },
  handler: async (ctx, args) => {
    const board = await ctx.db.get(args.boardId);
    if (!board) throw new ConvexError({ code: 404, message: "Board not found" });
    const { user, role } = await requireMember(ctx, args.email, board.teamId);
    if (role === "viewer") {
      throw new ConvexError({ code: 403, message: "Viewers cannot create cards" });
    }
    const col = await ctx.db.get(args.columnId);
    if (!col || col.boardId !== board._id) {
      throw new ConvexError({ code: 404, message: "Column not found" });
    }
    const now = Date.now();
    const desc = args.description ?? "";
    const cardId = await ctx.db.insert("cards", {
      teamId: board.teamId,
      boardId: board._id,
      columnId: col._id,
      title: args.title,
      description: desc,
      searchText: `${args.title} ${desc}`,
      priority: args.priority ?? "medium",
      assigneeId: user._id,
      position: col.cardCount,
      version: 1,
      createdAt: now,
      updatedAt: now,
      clientSentAt: args.clientSentAt ?? now,
    });
    await ctx.db.patch(col._id, { cardCount: col.cardCount + 1 });
    await ctx.db.patch(board._id, {
      latestSentAt: args.clientSentAt ?? now,
      latestCardId: cardId,
      latestVersion: 1,
    });
    await ctx.db.insert("auditLog", {
      teamId: board.teamId,
      boardId: board._id,
      cardId,
      actorId: user._id,
      action: "card.create",
      detail: args.title,
      createdAt: now,
    });
    await ctx.scheduler.runAfter(0, internal.jobs.dispatchEvent, {
      teamId: board.teamId,
      boardId: board._id,
      cardId,
      eventType: "card.created",
      payload: JSON.stringify({ cardId, title: args.title }),
    });
    return { id: cardId, version: 1 };
  },
});

export const updateCard = mutation({
  args: {
    email: v.string(),
    cardId: v.id("cards"),
    title: v.string(),
    description: v.optional(v.string()),
    priority: v.union(v.literal("low"), v.literal("medium"), v.literal("high"), v.literal("urgent")),
    expectedVersion: v.number(),
    clientSentAt: v.optional(v.number()),
  },
  handler: async (ctx, args) => {
    const card = await ctx.db.get(args.cardId);
    if (!card) throw new ConvexError({ code: 404, message: "Card not found" });
    const { user, role } = await requireMember(ctx, args.email, card.teamId);
    if (role === "viewer") {
      throw new ConvexError({ code: 403, message: "Viewers cannot update cards" });
    }
    if (card.version !== args.expectedVersion) {
      throw new ConvexError({
        code: 409,
        message: `Expected v${args.expectedVersion}, server is v${card.version}`,
        current: {
          version: card.version,
          title: card.title,
          description: card.description,
          priority: card.priority,
          columnId: card.columnId,
        },
      });
    }
    const now = Date.now();
    const nextVersion = card.version + 1;
    const desc = args.description ?? card.description;
    await ctx.db.patch(card._id, {
      title: args.title,
      description: desc,
      searchText: `${args.title} ${desc}`,
      priority: args.priority,
      version: nextVersion,
      updatedAt: now,
      clientSentAt: args.clientSentAt ?? now,
    });
    await ctx.db.patch(card.boardId, {
      latestSentAt: args.clientSentAt ?? now,
      latestCardId: card._id,
      latestVersion: nextVersion,
    });
    await ctx.db.insert("auditLog", {
      teamId: card.teamId,
      boardId: card.boardId,
      cardId: card._id,
      actorId: user._id,
      action: "card.update",
      detail: `v${nextVersion}: ${args.title}`,
      createdAt: now,
    });
    return { id: card._id, version: nextVersion };
  },
});

export const deleteCard = mutation({
  args: {
    email: v.string(),
    cardId: v.id("cards"),
  },
  handler: async (ctx, args) => {
    const card = await ctx.db.get(args.cardId);
    if (!card) throw new ConvexError({ code: 404, message: "Card not found" });
    const { user, role } = await requireMember(ctx, args.email, card.teamId);
    if (role !== "admin") {
      throw new ConvexError({ code: 403, message: "Only admins can delete cards" });
    }
    const col = await ctx.db.get(card.columnId);
    if (col) {
      await ctx.db.patch(col._id, { cardCount: Math.max(0, col.cardCount - 1) });
    }
    await ctx.db.delete(card._id);
    await ctx.db.insert("auditLog", {
      teamId: card.teamId,
      boardId: card.boardId,
      cardId: card._id,
      actorId: user._id,
      action: "card.delete",
      detail: card.title,
      createdAt: Date.now(),
    });
    return { deleted: true };
  },
});

export const moveCard = mutation({
  args: {
    email: v.string(),
    cardId: v.id("cards"),
    targetColumnId: v.id("columns"),
    targetPosition: v.number(),
    expectedVersion: v.number(),
    clientSentAt: v.optional(v.number()),
    reindexMode: v.optional(v.union(v.literal("full"), v.literal("fractional"))),
  },
  handler: async (ctx, args) => {
    const card = await ctx.db.get(args.cardId);
    if (!card) throw new ConvexError({ code: 404, message: "Card not found" });
    const { user, role } = await requireMember(ctx, args.email, card.teamId);
    if (role === "viewer") {
      throw new ConvexError({ code: 403, message: "Viewers cannot move cards" });
    }
    if (card.version !== args.expectedVersion) {
      throw new ConvexError({
        code: 409,
        message: `Expected v${args.expectedVersion}, server is v${card.version}`,
        current: { version: card.version, columnId: card.columnId },
      });
    }

    const srcCol = await ctx.db.get(card.columnId);
    const dstCol = await ctx.db.get(args.targetColumnId);
    if (!srcCol || !dstCol || dstCol.boardId !== card.boardId) {
      throw new ConvexError({ code: 404, message: "Target column not found" });
    }

    const mode = args.reindexMode ?? "full";
    const now = Date.now();
    const nextVersion = card.version + 1;
    let reindexed = 0;
    let newPos = args.targetPosition;

    if (mode === "full") {
      // Exact SPEC.md behavior: re-index sibling positions in source & destination columns atomically
      const srcSiblings = await ctx.db
        .query("cards")
        .withIndex("by_board_col_pos", (q) =>
          q.eq("boardId", card.boardId).eq("columnId", srcCol._id),
        )
        .collect();
      let idx = 0;
      for (const s of srcSiblings) {
        if (s._id === card._id) continue;
        if (s.position !== idx) {
          await ctx.db.patch(s._id, { position: idx });
          reindexed++;
        }
        idx++;
      }

      if (dstCol._id !== srcCol._id) {
        const dstSiblings = await ctx.db
          .query("cards")
          .withIndex("by_board_col_pos", (q) =>
            q.eq("boardId", card.boardId).eq("columnId", dstCol._id),
          )
          .collect();
        let pos = 0;
        for (const s of dstSiblings) {
          if (pos === args.targetPosition) pos++;
          if (s.position !== pos) {
            await ctx.db.patch(s._id, { position: pos });
            reindexed++;
          }
          pos++;
        }
      }
    } else {
      // Idiomatic Convex O(1) move: place above current first card using fractional position
      const topCard = await ctx.db
        .query("cards")
        .withIndex("by_board_col_pos", (q) =>
          q.eq("boardId", card.boardId).eq("columnId", dstCol._id),
        )
        .first();
      newPos = topCard ? topCard.position - 1 : 0;
    }

    await ctx.db.patch(card._id, {
      columnId: dstCol._id,
      position: newPos,
      version: nextVersion,
      updatedAt: now,
      clientSentAt: args.clientSentAt ?? now,
    });

    if (dstCol._id !== srcCol._id) {
      await ctx.db.patch(srcCol._id, { cardCount: Math.max(0, srcCol.cardCount - 1) });
      await ctx.db.patch(dstCol._id, { cardCount: dstCol.cardCount + 1 });
    }

    await ctx.db.patch(card.boardId, {
      latestSentAt: args.clientSentAt ?? now,
      latestCardId: card._id,
      latestVersion: nextVersion,
    });

    await ctx.db.insert("auditLog", {
      teamId: card.teamId,
      boardId: card.boardId,
      cardId: card._id,
      actorId: user._id,
      action: "card.move",
      detail: `${srcCol.slug} -> ${dstCol.slug} (v${nextVersion}, reindexed ${reindexed})`,
      createdAt: now,
    });

    await ctx.scheduler.runAfter(0, internal.jobs.dispatchEvent, {
      teamId: card.teamId,
      boardId: card.boardId,
      cardId: card._id,
      eventType: "card.moved",
      payload: JSON.stringify({
        cardId: card._id,
        from: srcCol.slug,
        to: dstCol.slug,
        version: nextVersion,
      }),
    });

    return { id: card._id, version: nextVersion, reindexed };
  },
});

export const seedBatch = mutation({
  args: {
    email: v.string(),
    boardId: v.id("boards"),
    offset: v.number(),
    count: v.number(),
    clientSentAt: v.optional(v.number()),
  },
  handler: async (ctx, args) => {
    const board = await ctx.db.get(args.boardId);
    if (!board) throw new ConvexError({ code: 404, message: "Board not found" });
    const { user, role } = await requireMember(ctx, args.email, board.teamId);
    if (role === "viewer") {
      throw new ConvexError({ code: 403, message: "Viewers cannot seed cards" });
    }
    const cols = await ctx.db
      .query("columns")
      .withIndex("by_board_pos", (q) => q.eq("boardId", board._id))
      .collect();
    const priorities = ["urgent", "high", "medium", "low"] as const;
    const topics = [
      "Nordic VAT reconciliation",
      "Hamburg port customs clearance",
      "SEPA direct debit batch",
      "GDPR vendor compliance review",
      "Enterprise contract renewal",
      "Quarterly payroll ledger audit",
    ];
    const now = Date.now();
    const addedPerCol = [0, 0, 0, 0];

    for (let i = 0; i < args.count; i++) {
      const n = args.offset + i + 1;
      const colIdx = i % cols.length;
      const col = cols[colIdx]!;
      const topic = topics[n % topics.length]!;
      const title = `ERP-${10000 + n} ${topic} #${n}`;
      const description = `Automated stress-test ERP record #${n} for Nordic VAT, SEPA settlement, and Hamburg logistics verification.`;
      await ctx.db.insert("cards", {
        teamId: board.teamId,
        boardId: board._id,
        columnId: col._id,
        title,
        description,
        searchText: `${title} ${description}`,
        priority: priorities[n % 4]!,
        assigneeId: user._id,
        position: col.cardCount + addedPerCol[colIdx]!,
        version: 1,
        createdAt: now,
        updatedAt: now,
        clientSentAt: args.clientSentAt ?? now,
      });
      addedPerCol[colIdx]!++;
    }

    for (let i = 0; i < cols.length; i++) {
      if (addedPerCol[i]! > 0) {
        await ctx.db.patch(cols[i]!._id, {
          cardCount: cols[i]!.cardCount + addedPerCol[i]!,
        });
      }
    }

    return { inserted: args.count };
  },
});
