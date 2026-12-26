import 'package:flutter/material.dart';

import 'hub_session.dart';
import 'messages.dart';

class InputReview extends StatelessWidget {
  const InputReview(this.hub, this.id, {super.key});
  final HubSession hub;
  final String id;

  @override
  Widget build(BuildContext context) {
    final labels = messagesFor(context);
    if (hub.awaitingDraftData(id)) {
      // A surface with no data has no final replay frame. Keep a deliberate
      // escape hatch without treating an incomplete form as a mismatch.
      return SingleChildScrollView(
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(labels.waitingForForm),
            TextButton(
              onPressed: () async {
                final discard = await showDialog<bool>(
                  context: context,
                  builder: (context) => AlertDialog(
                    content: Text(labels.discardWaitingDraft),
                    actions: [
                      TextButton(
                        onPressed: () => Navigator.pop(context, false),
                        child: Text(labels.cancel),
                      ),
                      TextButton(
                        onPressed: () => Navigator.pop(context, true),
                        child: Text(labels.discardDraft),
                      ),
                    ],
                  ),
                );
                if (context.mounted && discard == true) {
                  hub.reviewInput(id, restore: false, discardPending: true);
                }
              },
              child: Text(labels.discardDraft),
            ),
          ],
        ),
      );
    }
    return SingleChildScrollView(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(labels.reviewDraft),
          for (final field in hub.skippedDrafts(id))
            Text(labels.skippedDraft(field)),
          Wrap(
            children: [
              if (hub.canRestore(id))
                FilledButton(
                  onPressed: () => hub.reviewInput(id, restore: true),
                  child: Text(labels.restoreDraft),
                ),
              TextButton(
                onPressed: () => hub.reviewInput(id, restore: false),
                child: Text(labels.useNewValues),
              ),
            ],
          ),
        ],
      ),
    );
  }
}
