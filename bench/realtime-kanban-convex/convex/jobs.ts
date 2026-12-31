import { internalMutation } from "./_generated/server";
import { v } from "convex/values";

export const dispatchEvent = internalMutation({
  args: {
    teamId: v.id("teams"),
    boardId: v.id("boards"),
    cardId: v.optional(v.id("cards")),
    eventType: v.string(),
    payload: v.string(),
  },
  handler: async (ctx, args) => {
    const now = Date.now();
    await ctx.db.insert("webhookDispatches", {
      teamId: args.teamId,
      boardId: args.boardId,
      cardId: args.cardId,
      eventType: args.eventType,
      payload: args.payload,
      status: "delivered",
      attempts: 1,
      createdAt: now,
      processedAt: now,
    });
  },
});
