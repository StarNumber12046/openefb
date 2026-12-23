# Wire compatibility with the efbX cloud

The unchanged efbX frontend expects the efbX cloud's routes, payloads and static assets. We will reimplement that surface wire-compatibly rather than redesign it or migrate the frontend in the same change. Compatibility makes verification concrete — responses can be compared against the original — and limits the change to configuration for existing users. Any cleanup of the wire format is a separate, later decision.
