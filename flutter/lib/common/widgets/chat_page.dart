import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/models/chat_model.dart';
import 'package:get/get.dart';
import 'package:provider/provider.dart';

import '../../mobile/pages/home_page.dart';

enum ChatPageType {
  mobileMain,
  desktopCM,
}

class ChatPage extends StatelessWidget implements PageShape {
  late final ChatModel chatModel;
  final ChatPageType? type;

  ChatPage({ChatModel? chatModel, this.type}) {
    this.chatModel = chatModel ?? gFFI.chatModel;
  }

  @override
  final title = translate("Chat");

  @override
  final icon = unreadTopRightBuilder(gFFI.chatModel.mobileUnreadSum);

  @override
  final appBarActions = [
    PopupMenuButton<MessageKey>(
        tooltip: "",
        icon: unreadTopRightBuilder(gFFI.chatModel.mobileUnreadSum,
            icon: Icon(Icons.group)),
        itemBuilder: (context) {
          // only mobile need [appBarActions], just bind gFFI.chatModel
          final chatModel = gFFI.chatModel;
          return chatModel.messages.entries.map((entry) {
            final key = entry.key;
            final user = entry.value.chatUser;
            final client = gFFI.serverModel.clients
                .firstWhereOrNull((e) => e.id == key.connId);
            final connected =
                gFFI.serverModel.clients.any((e) => e.id == key.connId);
            return PopupMenuItem<MessageKey>(
              child: Row(
                children: [
                  Icon(
                          key.isOut
                              ? Icons.call_made_rounded
                              : Icons.call_received_rounded,
                          color: MyTheme.accent)
                      .marginOnly(right: 6),
                  Text("${user.firstName}   ${user.id}"),
                  if (connected)
                    Container(
                      width: 10,
                      height: 10,
                      decoration: BoxDecoration(
                          shape: BoxShape.circle,
                          color: Color.fromARGB(255, 46, 205, 139)),
                    ).marginSymmetric(horizontal: 2),
                  if (client != null)
                    unreadMessageCountBuilder(client.unreadChatMessageCount)
                        .marginOnly(left: 4)
                ],
              ),
              value: key,
            );
          }).toList();
        },
        onSelected: (key) {
          gFFI.chatModel.changeCurrentKey(key);
        })
  ];

  @override
  Widget build(BuildContext context) {
    return ChangeNotifierProvider.value(
      value: chatModel,
      child: Container(
        color: Theme.of(context).scaffoldBackgroundColor,
        child: Consumer<ChatModel>(
          builder: (context, chatModel, child) {
            final readOnly = type == ChatPageType.mobileMain &&
                    (chatModel.currentKey.connId == ChatModel.clientModeID ||
                        gFFI.serverModel.clients.every((e) =>
                            e.id != chatModel.currentKey.connId ||
                            chatModel.currentUser == null)) ||
                type == ChatPageType.desktopCM &&
                    gFFI.serverModel.clients
                            .firstWhereOrNull(
                                (e) => e.id == chatModel.currentKey.connId)
                            ?.disconnected ==
                        true;
            return Column(
              children: [
                if (chatModel.historyLimited)
                  Padding(
                    padding: const EdgeInsets.all(8),
                    child: Text(translate('chat-history-limited-tip')),
                  ),
                Expanded(
                  child: SelectionArea(
                    child: Column(
                      children: [
                        Expanded(
                          child: ChatMessages(
                            messages: chatModel.messages[chatModel.currentKey]
                                    ?.chatMessages ??
                                const [],
                            me: chatModel.me,
                          ),
                        ),
                        if (!readOnly)
                          ChatInput(chatModel,
                              hint: translate('Write a message')),
                      ],
                    ),
                  ),
                ),
              ],
            ).paddingOnly(bottom: 8);
          },
        ),
      ),
    );
  }
}

/// The messages of one conversation, with the newest first in the list and lowest on the screen.
class ChatMessages extends StatefulWidget {
  final List<ChatMessage> messages;
  final ChatUser me;

  const ChatMessages({Key? key, required this.messages, required this.me})
      : super(key: key);

  @override
  State<ChatMessages> createState() => _ChatMessagesState();
}

class _ChatMessagesState extends State<ChatMessages> {
  final _scrollController = ScrollController();

  @override
  void dispose() {
    _scrollController.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return GestureDetector(
      onTap: () => FocusScope.of(context).requestFocus(FocusNode()),
      child: LayoutBuilder(
        builder: (context, constraints) => Stack(
          children: [
            ListView.builder(
              controller: _scrollController,
              reverse: true,
              padding: EdgeInsets.zero,
              itemCount: widget.messages.length,
              itemBuilder: (context, i) => _message(
                context,
                widget.messages[i],
                i + 1 < widget.messages.length ? widget.messages[i + 1] : null,
                constraints.maxWidth * 0.7,
              ),
            ),
            Positioned(
              left: 0,
              right: 0,
              bottom: 10,
              child: ListenableBuilder(
                listenable: _scrollController,
                builder: (context, _) => _scrollController.hasClients &&
                        _scrollController.offset > 200
                    ? _toNewest(context)
                    : const SizedBox.shrink(),
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _toNewest(BuildContext context) => SizedBox(
        height: 30,
        child: RawMaterialButton(
          elevation: 5,
          fillColor: Theme.of(context).scaffoldBackgroundColor,
          shape: const CircleBorder(),
          onPressed: () => _scrollController.animateTo(0,
              duration: const Duration(milliseconds: 300),
              curve: Curves.easeInOut),
          child: Icon(Icons.arrow_downward,
              size: 18, color: Theme.of(context).primaryColor),
        ),
      );

  Widget _message(BuildContext context, ChatMessage message,
      ChatMessage? previous, double maxWidth) {
    final isOwn = message.user.id == widget.me.id;
    final startsDay = previous == null ||
        !DateUtils.isSameDay(previous.createdAt, message.createdAt);
    final time = message.createdAt;
    return Column(
      children: [
        if (startsDay)
          Padding(
            padding: const EdgeInsets.symmetric(vertical: 20),
            child: Text(
              DateUtils.isSameDay(time, DateTime.now())
                  ? _clock(time)
                  : '${MaterialLocalizations.of(context).formatMediumDate(time)} ${_clock(time)}',
              style: const TextStyle(color: Colors.grey),
            ),
          ),
        Container(
          alignment: isOwn
              ? AlignmentDirectional.centerEnd
              : AlignmentDirectional.centerStart,
          margin: EdgeInsets.only(
            left: 10,
            right: 10,
            top: startsDay
                ? 0
                : previous.user.id == message.user.id
                    ? 2
                    : 15,
          ),
          child: Container(
            constraints: BoxConstraints(maxWidth: maxWidth),
            padding: const EdgeInsets.all(11),
            decoration: BoxDecoration(
              color: isOwn ? MyTheme.accent : Colors.blueGrey,
              borderRadius: BorderRadiusDirectional.only(
                topStart: const Radius.circular(8),
                topEnd: const Radius.circular(8),
                bottomStart: Radius.circular(isOwn ? 8 : 2),
                bottomEnd: Radius.circular(isOwn ? 2 : 8),
              ),
            ),
            child: Column(
              crossAxisAlignment:
                  isOwn ? CrossAxisAlignment.end : CrossAxisAlignment.start,
              children: [
                Text(message.text, style: const TextStyle(color: Colors.white)),
                Text(
                  _clock(time),
                  style: const TextStyle(color: Colors.white, fontSize: 8),
                ).marginOnly(top: 3),
              ],
            ),
          ),
        ),
      ],
    );
  }

  static String _clock(DateTime time) =>
      '${time.hour}:${time.minute.toString().padLeft(2, '0')}';
}

/// The field for a new message. Enter sends it, as the focus node of the model decides; Shift+Enter begins a line.
class ChatInput extends StatelessWidget {
  final ChatModel model;
  final String? hint;

  const ChatInput(this.model, {Key? key, this.hint}) : super(key: key);

  @override
  Widget build(BuildContext context) {
    return SafeArea(
      top: false,
      bottom: false,
      child: Padding(
        padding: const EdgeInsets.fromLTRB(8, 16, 8, 8),
        child: Row(
          children: [
            Expanded(
              child: TextField(
                focusNode: model.inputNode,
                controller: model.textController,
                minLines: 1,
                maxLines: 5,
                style: TextStyle(
                    fontSize: 14,
                    color: Theme.of(context).textTheme.titleLarge?.color),
                decoration: InputDecoration(
                  isDense: true,
                  hintText: hint,
                  filled: true,
                  fillColor: Theme.of(context).colorScheme.background,
                  contentPadding: const EdgeInsets.all(10),
                  border: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(10.0),
                    borderSide: const BorderSide(
                      width: 1,
                      style: BorderStyle.solid,
                    ),
                  ),
                ),
              ),
            ),
            ValueListenableBuilder<TextEditingValue>(
              valueListenable: model.textController,
              builder: (context, value, _) => value.text.isEmpty
                  ? const SizedBox.shrink()
                  : InkWell(
                      onTap: model.sendDraft,
                      child: const Padding(
                        padding: EdgeInsets.symmetric(horizontal: 6),
                        child: Icon(Icons.send, color: MyTheme.accent),
                      ),
                    ),
            ),
          ],
        ),
      ),
    );
  }
}
