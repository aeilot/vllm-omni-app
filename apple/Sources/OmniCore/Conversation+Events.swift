extension Conversation {
    /// Every event in order, until the conversation is over.
    ///
    /// Iterate over this once. Cancelling the task that does so does not end the
    /// conversation, so call `close()` for that.
    public var events: AsyncStream<Event> {
        AsyncStream { await self.nextEvent() }
    }
}
