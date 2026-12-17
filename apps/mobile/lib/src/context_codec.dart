import 'dart:convert';

import 'models.dart';

/// The legacy Basic Catalog accepts only scalar context entries. Preserve the
/// expression tree until the user clicks in a specific template instance.
Json prepareMessage(Json message) {
  if (message['version'] == '1.0' || message['updateComponents'] == null) {
    return message;
  }
  final copy = jsonDecode(jsonEncode(message)) as Json;
  for (final component in copy['updateComponents']['components'] as List) {
    final event = component['action']?['event'];
    if (event is Map && event['context'] is Map) {
      event['context'] = {'inputJson': jsonEncode(event['context'])};
    }
  }
  return copy;
}

Json eventContext(Map event, {required bool legacy}) {
  final context = event['context'] as Json? ?? {};
  if (legacy && context['inputJson'] is String) {
    return jsonDecode(context['inputJson']) as Json;
  }
  return context;
}
