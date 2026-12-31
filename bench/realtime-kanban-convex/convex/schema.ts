import { defineSchema, defineTable } from "convex/server";
import { v } from "convex/values";

export default defineSchema({
  teams: defineTable({
    slug: v.string(),
    name: v.string(),
  }).index("by_slug", ["slug"]),

  users: defineTable({
    email: v.string(),
    name: v.string(),
    avatarColor: v.string(),
  }).index("by_email", ["email"]),

  teamMembers: defineTable({
    teamId: v.id("teams"),
    userId: v.id("users"),
    role: v.union(v.literal("admin"), v.literal("member"), v.literal("viewer")),
  })
    .index("by_team_user", ["teamId", "userId"])
    .index("by_team", ["teamId"]),

  boards: defineTable({
    teamId: v.id("teams"),
    slug: v.string(),
    name: v.string(),
    latestSentAt: v.number(),
    latestCardId: v.optional(v.id("cards")),
    latestVersion: v.number(),
  }).index("by_team", ["teamId"]),

  columns: defineTable({
    boardId: v.id("boards"),
    slug: v.string(),
    name: v.string(),
    position: v.number(),
    wipLimit: v.number(),
    cardCount: v.number(),
  }).index("by_board_pos", ["boardId", "position"]),

  cards: defineTable({
    teamId: v.id("teams"),
    boardId: v.id("boards"),
    columnId: v.id("columns"),
    title: v.string(),
    description: v.string(),
    searchText: v.string(),
    priority: v.union(
      v.literal("low"),
      v.literal("medium"),
      v.literal("high"),
      v.literal("urgent"),
    ),
    assigneeId: v.optional(v.id("users")),
    position: v.number(),
    version: v.number(),
    createdAt: v.number(),
    updatedAt: v.number(),
    clientSentAt: v.number(),
  })
    .index("by_board_col_pos", ["boardId", "columnId", "position"])
    .index("by_board_updated", ["boardId", "updatedAt"])
    .searchIndex("search_title_desc", {
      searchField: "searchText",
      filterFields: ["boardId", "priority", "assigneeId", "columnId"],
    }),

  cardComments: defineTable({
    teamId: v.id("teams"),
    cardId: v.id("cards"),
    authorId: v.id("users"),
    body: v.string(),
    createdAt: v.number(),
    clientSentAt: v.number(),
  }).index("by_card", ["cardId", "createdAt"]),

  auditLog: defineTable({
    teamId: v.id("teams"),
    boardId: v.id("boards"),
    cardId: v.optional(v.id("cards")),
    actorId: v.id("users"),
    action: v.string(),
    detail: v.string(),
    createdAt: v.number(),
  }).index("by_board", ["boardId", "createdAt"]),

  boardPresence: defineTable({
    boardId: v.id("boards"),
    sessionKey: v.string(),
    userId: v.id("users"),
    userName: v.string(),
    avatarColor: v.string(),
    activeCardId: v.optional(v.id("cards")),
    lastSeenAt: v.number(),
  })
    .index("by_board", ["boardId"])
    .index("by_board_session", ["boardId", "sessionKey"]),

  webhookDispatches: defineTable({
    teamId: v.id("teams"),
    boardId: v.id("boards"),
    cardId: v.optional(v.id("cards")),
    eventType: v.string(),
    payload: v.string(),
    status: v.string(),
    attempts: v.number(),
    createdAt: v.number(),
    processedAt: v.number(),
  }).index("by_board", ["boardId", "createdAt"]),
});
