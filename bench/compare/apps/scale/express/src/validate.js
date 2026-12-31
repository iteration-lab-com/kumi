/** A whole number from min to max. */
const inRange = (value, min, max) => Number.isInteger(value) && value >= min && value <= max;

/** Text of at most max characters. */
const isText = (value, max) => typeof value === "string" && [...value].length <= max;

const invalid = (res, message) => res.status(422).json({ error: "invalid", message });
const notFound = (res) => res.status(404).json({ error: "not_found", message: "Not found." });

module.exports = { inRange, isText, invalid, notFound };
