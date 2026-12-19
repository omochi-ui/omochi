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
